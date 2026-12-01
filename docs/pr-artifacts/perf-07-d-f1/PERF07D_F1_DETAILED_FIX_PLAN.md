# PERF-07-D-F1 — Complete demand acceptance, repair the probe lock, and reconcile evidence

**Review date:** 2026-11-29, America/Los_Angeles.
**Repository:** `yduchesne/quervant`.
**Delivery target:** the existing draft [PR #138](https://github.com/yduchesne/quervant/pull/138), branch `dev/perf-07-d`.
**Disposition at review:** changes required before PERF-07-D acceptance. Production correctness was inspected; no new production result defect was demonstrated. The required repairs concern incomplete acceptance tests, a pre-existing mandatory build-gate failure, and inaccurate or missing evidence.
**Plan type:** a narrow amendment to the approved D plan, following `docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md`, especially §§3A–3F and 37–40. This document specifies the remaining delta; it does not authorize a new demand design.

## 0. Execution contract

This document is an execution plan, not a report that its fixes have run. The review environment had no usable Cargo executable. Review consisted of source inspection, comparison with the approved plan and fresh repository refs, independent artifact/hash validation, and direct inspection of current hosted job results. All Rust acceptance commands below remain work for the coding agent.

Once the user authorizes execution, perform this entire plan on the existing PR. Do not create a second feature branch/PR for delivery, mark the PR ready, merge, release, or start the PERF-07-I timing campaign. A detached task worktree may be used for isolation and pushed normally to the existing branch. This plan explicitly authorizes **one previously prohibited lockfile edit**, exactly as specified in §7 and Appendix A; no manifest or dependency-design change is authorized.

> **Continuous execution authorization:** Execute the approved plan from its authorized starting point through all remaining prescribed work without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an explicitly applicable HARD STOP, a genuinely missing human decision, or an essential external dependency that prevents that work. When the obstacle is isolated, record its scope and continue every independent, safe, authorized task. Do not reinterpret an informational checkpoint as a request for approval.

Use the decision matrix in §12 before pausing or changing a prescribed action. The coding agent may repair its own mechanical implementation mistakes against the fixed contract. It may not alter an expected value, invent a fallback, add production switches, approve a new semantic exception, or weaken an oracle to obtain a green result. A newly exposed production defect requires a scoped stop and a new design amendment.

### 0.1 Immutable identities

Resolve full SHAs and trees; do not use branch names as evidence identities.

| Role | Commit | Tree / meaning |
|---|---|---|
| `BASE_D` / inspected `origin/main` | `7918c9cffa46ad3d753f913ccd9d97daf6b3750a` | `ac373d52af6b2794aca0509e25c41ccbf355c845`; merged C-F1 |
| `RED_D` | `742b8905ce96de4c2b8362ede3a1fc94e0d5bb62` | `7e88b3e6fb432f2b3757c7cc95caeaea14445437` |
| original `TESTED_D` in report/freeze | `5f86bcc27f7705b5ef48d309a2b1e92899c6989a` | `eac5a5309ee4c32ec11a31e7c77b8eb588605253` |
| actual original final-command source | `5e12971c31274518300c1dc116ddc8e4111fcd7b` | `c396523eaf8df7d95af9e477a33dbbb7c34ce5c9`; clean docs-only successor of `TESTED_D` |
| reviewed `H_D` = **`FIX_BASE`** | **`ce9221e8485c06f3c68b2ccbe66ef7f2878ced79`** | **`87555466b2213ec97db19e8e188531aa5b9f1401`** |
| reviewed hosted merge ref | `d1b649267527b3e3c6a33e9a9edff9fcca193675` | parents `BASE_D`, `H_D`; tree is identical to reviewed `H_D` |
| `FIX_TESTED` | assigned after all code/test/lock edits are committed | One clean source revision for every final local acceptance command |
| `H_FIX` | assigned after docs/evidence closeout | `FIX_TESTED..H_FIX` changes only `docs/`; every non-docs blob identical |

Approved original plan: `docs/pr-artifacts/perf-07-d/PERF07D_DETAILED_IMPLEMENTATION_PLAN.md`, SHA-256 `80db91dee42d3405aa1f431c05d2ab74189e8d4ecad33e683a28878af3b8deef`. Keep it byte-identical. This amendment takes precedence only for its explicit remaining changes, lockfile exception, evidence corrections, and updated delivery states.

### 0.2 Terminal states

Keep implementation, local acceptance, hosted acceptance, and delivery separate.

| Condition | Required status |
|---|---|
| Any required local case/gate missing, failed, or unexecuted | `PERF07_D_F1_BLOCKED`; identify the gate and failure class |
| All local implementation/correctness/evidence gates pass; current-head hosted results unavailable or incomplete within the fixed observation bound | `PERF07_D_F1_LOCAL_ACCEPTANCE_PASS_CI_PENDING` |
| All local gates pass, but a required current-head hosted job finishes failed/cancelled/timed-out/action-required or unexpectedly skipped | `PERF07_D_F1_LOCAL_ACCEPTANCE_PASS_CI_FAILED`; retain the actual conclusion and cause; no acceptance claim |
| All local and current-head hosted requirements pass | `PERF07_D_F1_ACCEPTANCE_PASS` |
| Head pushed and existing draft PR verified to equal `H_FIX` | independent field `DELIVERY_STATUS=DELIVERED` |
| No verified push / PR head equality | `DELIVERY_STATUS=NOT_DELIVERED` |

Do not convert a green subset, old-head CI success, or a coverage percentage into acceptance. Do not mark the roadmap item DONE while a mandatory gate is open.

## 1. Review outcome and reconciliation

### 1.1 What is already delivered and preserved

The branch contains the planned `QueryDemand::{Legacy, NoScores, CountOnly}`, Legacy defaults, canonical CountOnly constructors, demand validation, demand-bound cursor fingerprints, `SnapshotLiveSummary`, strict unscored cardinality proof, generic/strict compile-time score modes, CountOnly aggregation, and batch propagation. Inspection found the intended ownership and validation order intact. The B/C owners, immutable snapshots, storage codecs, and direct lexical/typed/mutation-selection APIs remain shared.

The review independently verified all **80** historical manifest artifact byte counts/SHA-256 values, all **31** JSON/raw command pairs, the raw RED commit object, the full-index BASE→RED patch, and the frozen R01 witness at RED/TESTED/head. Twenty-nine final receipts attest clean `5e12971…`; two baseline receipts attest `BASE_D`. The only nonzero final command receipt is QA18, exit 101. `TESTED_D..H_D` has no non-docs diff. These facts establish provenance of the available evidence, not completeness of the test cases.

The named D library bodies and actual filesystem/RustFS tests passed in the archived runs. Their inventories are real, but some test names and worksheets claim more coverage than their assertions provide. Preserve the successful production implementation and historical artifacts; complete the missing proofs.

### 1.2 Current hosted status supersedes the old pending report

At reviewed `H_D`, [Rust CI run 46350864949](https://github.com/yduchesne/quervant/actions/runs/46350864949) completed successfully: `rust`, `msrv`, `rustfs`, `python-benchmark-framework`, and `benchmark-adapter-contract` all passed. The [RustFS job 141623828711](https://github.com/yduchesne/quervant/actions/runs/46350864949/job/141623828711) includes:

```text
HEAD is now at d1b6492 Merge ce9221e8485c06f3c68b2ccbe66ef7f2878ced79 into 7918c9cffa46ad3d753f913ccd9d97daf6b3750a
test perf07d_rf01_real_rustfs_demand_cold_and_pit ... ok
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

The synthetic merge tree is identical to `H_D`; this is valid reviewed-source hosted evidence. `--nocapture` is not needed for the named test result line. Comparative Adapters run `46350864990` also completed successfully; its full-correctness job was intentionally skipped and must be reported as skipped, not passed. These old-head results do not qualify the forthcoming `H_FIX`.

### 1.3 Required findings

Line references below refer to immutable `FIX_BASE`; locate functions by name after edits.

| ID | Required repair and concrete review evidence | Consequence / completion |
|---|---|---|
| F1 | **Restore adversarial acceptance:** S01 uses a fabricated summary instead of real invalid dictionary bytes (`score.rs:1190`); X01 omits late corruption before callback and ledger/allocation proofs (`execute.rs:4059`); Q02 has 16 rather than 24 searches and omits B/C/B1/B3 controls (`unified.rs:13506`); Q06 has 30 rather than 38 searches (`14406`); Q07 omits real normless corruption and sibling controls (`14570`). | Passing tests can miss validation, optional-refusal, error-precedence, or sibling regressions. Complete §4 without redesigning production. |
| F2 | **Complete demand/output/batch oracles:** Q01 has no per-request score observations and 120 rather than 100 searches; Q03 checks only sort-tuple length; Q04 omits CountOnly aggregation's zero-score assertion; Q05 uses the wrong schema and incomplete cancellation/measurement assertions; Q08's empty “NoScores” request is Legacy; B01 accepts arbitrary `Some` scores; B02 substitutes an extra first page for the old-token/new-PIT rejection. | A route can do forbidden work, return wrong projections/scores, or mishandle stale cursors while the named body passes. Complete §§3, 5. |
| F3 | **Complete real-boundary assertions:** filesystem D walk checks field names rather than values (`perf06_c2_physical.rs:3374`); D Legacy controls lack full response/token oracles; RustFS CountOnly misses identity and its Legacy controls are incomplete (`pr15g_b_rustfs.rs:1292` onward). | Claimed 73/27 complete per-hit checks are overstated. Preserve real topology and schedules; repair §6. |
| F4 | **Close mandatory QA18:** selected probe lock still has core→zstd and no lz4_flex/twox-hash, although BASE/head core defaults to stored-lz4. | Pre-existing lock drift, not a D runtime defect. Apply the single canonical patch in §7/Appendix A; run exact locked stable/MSRV checks. |
| F5 | **Repair evidence and reporting:** missing RED command receipt, missing baseline QA18 receipt, unavailable superseded diagnostics, absent Q05 P/B01 F,R measurements, wrong absolute line totals, stale identities and unsupported worksheet claims. | Preserve historical bytes and add an explicit correction/current evidence package under §8. |

### 1.4 Classification of existing work

| Capability/evidence | Classification | Treatment |
|---|---|---|
| Demand architecture and propagation | DONE, NOT FULLY VERIFIED | Preserve production; strengthen required acceptance |
| A01/A02/A03 public validation/defaults/fingerprint tests | DONE + VERIFIED for inspected cases | Byte-preserve bodies; execute in final D regression |
| Original R01 source/patch causal construction | DONE + VERIFIED | Freeze exact witness; obtain original receipt or explicitly labelled immutable-RED replay |
| S01/X01/Q01–Q08/B01/B02 mandatory coverage | PARTIAL | Amend only the prescribed D bodies/helpers |
| Real FsDirectory/RustFS topology and execution | DONE + VERIFIED for executed topology | Preserve; complete missing assertions and rerun |
| Selected probe locked build | BLOCKED by deterministic graph mismatch | Explicit one-file repair, then execute mandatory gate |
| Current-head original CI | DONE + VERIFIED | Correct old pending narrative; obtain new-head proof after push |
| Historical missing logs/claims and final measurements | PARTIAL | Recover or disclose, reexecute prescribed evidence, rebuild truthful closeout |

### 1.5 Explicitly deferred nonblocking observation

`execute_unified` still calls `project_selected_hits` after CountOnly returns an empty selected page. At this head the helper traverses no hits and performs no key/projection/reader work. No runtime defect was demonstrated. **Do not change production for this stylistic bypass in F1.** Record it as a low-impact remaining plan-detail deviation; the repaired CountOnly non-access assertions must prove the behavior actually required. This is not permission to hide real selected-hit work if the tests reveal it.

## 2. Scope, fixed architecture, and correctness contract

### 2.1 Allowed files and edit regions

| File | Authorized delta |
|---|---|
| `crates/quervant-core/src/search/score.rs` | Existing S01 body and D-only test helpers inside `#[cfg(test)]` |
| `crates/quervant-core/src/search/execute.rs` | Existing X01 body and D-only test helpers inside `#[cfg(test)]` |
| `crates/quervant-core/src/search/unified.rs` | Q01–Q08 bodies and D-only helpers; **R01 and all pre-D bodies/helpers frozen** |
| `crates/quervant-core/src/search/batch.rs` | B01/B02 and D-only fixture/assertion helpers |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | D I01 and D-only helpers |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | D RF01 and D-only helpers |
| `benchmarks/pr15i_b/selected_probe/Cargo.lock` | Exact Appendix A patch only |
| `docs/pr-artifacts/perf-07-d-f1/**` | This plan, execution report, correction register, command/raw evidence and manifests |
| `docs/PERF_OPTIMIZATION_ROADMAP.md` | One dated F1 subsection/link beside the existing D status, after results are known |

All other non-docs paths are frozen. In particular: no `Cargo.toml`, workspace/adapter lockfile, CI workflow, production Rust, new public API, observer semantics, new test body/name, codec, schema version, dependency update, storage/provider lifecycle, benchmark scenario, or generated golden bytes. Do not change `AGENTS.md`, the authoring guide, old B/C evidence, or the original D artifact tree. Mechanical imports/helper placement may change only within the listed D test regions. No new lint suppression is preauthorized.

The six Rust source/test files plus one lockfile are the complete non-docs allowlist. The final production source comparison must show **zero production Rust changes** from `FIX_BASE`.

### 2.2 Explicit reuse and ownership

Reuse the existing `Fixture`, `CopiedSegment`, native writer/reader factories, `p07a_snapshot`/`p07a_multi_snapshot`, existing corruption builders, `MetadataMeter`, B/C test control guards, B3 allocation probe, real batch meters, frozen scalar score oracle, and existing command/coverage recorders. Add small D-only assertion/fixture helpers where directed; never weaken a shared helper to change an old test's meaning.

Owner identity matters: B certificates and B1/B3 sticky refusals belong to the verified segment owner; C effective live flags belong to the immutable snapshot slot. A healthy comparison after a sticky refusal uses a **new** owner, not a cleared production cache. Ordinary corruption probes use separate owners from query attempts. PIT snapshots remain alive across writer commit and compaction. Remote commit publication remains owned by the existing writer; the accepted absent-key tombstone topology is retained.

### 2.3 Invariant-to-test traceability

| Invariant | Falsifiable requirement | Positive / adversarial checks |
|---|---|---|
| I1 Demand-specific work | Every new-mode request has zero seven-element BM25 activity; Legacy positive controls show actual preparation/scoring. | R01 preserved; Q01–Q08, X01, B01/B02 route checks; CountOnly + aggregation included |
| I2 Complete membership/validation | Query-required postings validate through the authoritative boundary before callbacks; bad df cannot become a count proof. | S01 real df3/two slots; X01 late zero frequency; Q06 F/P/combined/cap cases |
| I3 Optional cache/refusal safety | B/C reuse and B1/B3 refusal affect work/route, not results or required validation. | Q02's five independent control pairs and real masked old/new snapshots |
| I4 Complete output | Literal keys, ordered projected values, score bits, total, identity, aggregation and every token field are correct. | Q01/Q03/Q04/Q05/Q07/Q08; B01/B02; I01/RF01 |
| I5 Resource/cancellation cleanup | Exact boundaries fail with exact payloads; no partial response; held charges release; healthy recovery remains valid. | X01 ledger checks; Q05 exact limits/all cancellation positions; B01 handoff and invalid slot |
| I6 Intentional omitted-work boundary | Normless unqueried corrupt postings still fail Legacy reconstruction; new modes succeed without reading that list; siblings retain prior behavior. | Q07 real byte fixture + LexicalSearcher/TypedSearcher/select_keys controls |
| I7 Snapshot/cursor isolation | Old PIT remains stable, every token binds the actual snapshot/demand, stale or cross-mode tokens fail before reader work. | Q03 cross-mode; B02 old/new PIT; I01/RF01 stale rejection and held PIT |
| I8 Build closure | Standalone selected probe builds locked on supported stable and MSRV with unchanged manifests and unrelated pins. | Appendix A graph checks; QA18 + probe-msrv |
| I9 Evidence honesty | Each claimed case maps to assertions, a real execution, immutable source and retained raw bytes; historical gaps are disclosed. | §8 provenance/manifest; final traceability and adversarial review |

### 2.4 States, boundaries, and failure handling

| State/failure | Expected result and cleanup | Check |
|---|---|---|
| Empty, singleton, deleted, masked, repeated | Exact totals; no phantom continuation; CountOnly empty hits; snapshot identity preserved | Q02/Q04/Q08 |
| Dictionary df exceeds physical slots | Cardinality proof unavailable; ordinary postings mismatch remains authoritative | S01 |
| Last queried posting corrupt; early candidates available | Exact corruption before callback; no new B certificate; ledger released | X01/Q06 |
| Eager malformed column + lazy faults | Reader-admission error wins; no postings/candidate work | Q06 |
| Occurrence cap before late corruption | ResourceLimit limit5/requested6, exactly30 positional varint reads | Q06 |
| Optional metadata or allocation refusal | Existing generic/owned-key fallback succeeds; sticky owner stays refused | Q02 |
| At-limit / one-under | Exact success / exact ResourceLimit payload; complete recovery | Q05/B01 |
| Cancellation at each measured poll | Cancelled with no response; same-mode forced-local parity; recovery passes | Q05 |
| Invalid batch demand / stale PIT token | Exact slot error; no retained memory increase / exact CursorPitMismatch | B01/B02 |
| Two worker readers | Independent scoped observations, identical literal new-mode results | Q08 |
| Filesystem/RustFS mutation and compaction | New visibility at commit; held PIT unchanged; cold reopen has intended generation | I01/RF01 |
| Harness/service unavailable | Required gate BLOCKED; preserve diagnostics, continue independent work | §12 |

Partial remote I/O, crashes, distributed writers, unbounded stress, and new synchronization controls are not introduced by this fix. Existing regressions remain mandatory; do not invent a new service/fault framework. Timing claims are out of scope.

### 2.5 Oracle strategy and pre-implementation gate

Use literal corpus membership, ordered field values and fixed cursor tuples; the existing frozen scalar BM25 oracle; exact resource formulas; real checksummed corrupted containers; and actual low-level operation counters. Comparing only two production paths, counting tests, checking `is_ok()`, or asking a production helper to compute its own expected bytes does not suffice.

Before edits, create the F1 correctness worksheet mapping each row of §§4–7 to its existing body, fixture, independent expected result, observation snapshot and command. Name these escaping regressions explicitly: “compute BM25 then strip scores”; “return correct keys with stale projected bodies”; “accept arbitrary public Legacy scores”; “skip validation after the first K winners”; “return physical df after deletes”; “replace a stale-PIT rejection with an extra healthy query.” Confirm that the repaired assertions would reject each. No production change starts under this plan.

## 3. Shared assertion and observation protocol

### 3.1 Keep the exact test-body inventory

There remain exactly **16** `perf07d_` library bodies: A01/A02/A03/S01/R01/X01/Q01–Q08/B01/B02. Do not add a seventeenth body to compensate for an incomplete existing one. R01 includes its attribute and must stay byte-identical, SHA-256 `40b91f502c27a9a0f8fbf5b5a775d83b74c4bb2cbc48bfb9bbf9646e19ab5856` for the archived extraction. A01–A03 also remain unchanged.

All repaired attempts go inside their existing bodies. Add D-only helpers, not a replacement evaluator or generic test framework. Keep serial and parallel execution viable by using existing scoped/thread-local controls. Print one compact measured-summary line per body requiring actual values, after assertions, with a `PERF07D_F1 <ID>` prefix.

### 3.2 One-request observation sequence

For each measured **library-test** attempt (real integration tests retain their public result/provider observations without exposing cfg(test) hooks):

1. Build/prime the prescribed real fixture. Count setup reader probes separately and drop temporary setup handles where prescribed.
2. Create the D observation scope and reset existing D/B/C/C2/B2/B3 witnesses relevant to the row **after setup, before arming a control**. Then install only that row's scoped control/probe.
3. Execute exactly one request.
4. Immediately copy the observation values to locals, before any reader probe, recovery, comparison, or separate oracle request.
5. Assert the captured observations and the complete response/error. Drop control guards at the prescribed point.
6. Then perform the next scheduled attempt. A recovery has its own reset/capture/oracle.

`crate::search::score::perf07d_observation::score_activity()` must equal `(0,0,0,0,0,0,0)` for every NoScores/CountOnly primary, recovery, exact-limit success and cancellation attempt where the D scope is active. Keep the separately observed strict-cardinality helper outside this tuple. Do not broaden the tuple or redefine its counters. A positive Legacy query with matches requires actual preparation and a nonzero applicable scorer counter; a positive query with no match may prepare statistics while scoring zero hits. Pure-negative, typed-only and MatchAll Legacy requests retain their existing unscored policy.

Do not call an oracle through production scoring to obtain expected bits. Use `perf07d_bm25` and fixed corpus facts already present in the tests. Explicit field-sort cursors have `last_score == None`, including Legacy responses whose hits have scores.

**Reset ordering is mandatory:** existing `reset_witnesses()` clears `ForceLegacy` and the physical score-fault arm. Never call it after arming those controls. `perf07d_observation::Scope::new()` saves/restores only D Counts; explicitly reset `idf_observation` and `c3_score_observation` too.

Existing APIs to reuse, under their current module aliases:

| Purpose | Reset / capture / control |
|---|---|
| D score work | `perf07d_observation::reset()`, `score_activity()`, `counts().strict_df_calls`; also `idf_observation::reset()` and `c3_score_observation::reset()` |
| B positional/cache | `segment::postings::perf07b_observation::reset()` / `counts()`; `ForceValidationGuard::arm()` |
| C live work | `segment::live_docs::reset_work_counts()` / `capture_work_counts()`; `ForceCLocal::install()` |
| Strict/generic route | `reset_witnesses()`; `c2_observation::{strict_routes,legacy_routes,owned_key_fallback_segments}`; `ForceLegacy::apply()` |
| Physical evaluator | `physical::{strict_evaluator_calls,callbacks,strict_membership_observations,converted_rows}` |
| B1/B2 | `b2_observation::reset()`; `map_preparations()`, `ready_uses()`, `optional_fallbacks()` |
| B3 | `b3_observation::reset()`, `reader::reset_b3_counters()`; `b3_build_attempts()`, `b3_directory_builds()`, `b3_preflight_fallbacks()`; existing `B3ProbeReset`/`set_b3_probe` |
| Key/projection | `reader::perf07a_observation::reset()` / `counts()`; `reader::test_observation::reset()` / `selected_keys_owned()` |
| Membership callbacks | `execute::test_observation::reset()` / `count()`; reset predicate calls separately |

For C, use the actual fields `(decode_flags, intersection_flags, summary_scan_flags)`. The original plan's phrase “recount visits” refers to `summary_scan_flags`; do not invent an accessor. B fields include `position_varints`, `position_bytes`, `cache_hits`, `fully_validated_finishes`, `inserted_keys`, `cache_admissions`, `cache_refusals`, and `cache_evictions`.

CountOnly additionally requires zero strict-df calls, ordinal preparations/Ready uses, strict evaluator calls, selected-key ownership and selected projection work. **For successful complete requests**, its actual membership callback count equals the literal match total. Early reader/leaf failures specified to precede callbacks require0. Cancellation may interrupt after a partial number of callbacks: capture that actual value without requiring a full M or a partial response. These observers count operations, not elapsed time. Unchanged `snapshot.verification_count()` measures published verifications, not all acquisitions of a cached reader: do not overclaim zero reader opens from that counter alone.

### 3.3 Complete response means all of these

For each `UnifiedResponse`, assert exact total, expected generation, expected view, aggregation shape or absence, exact hit count, ordered `(key, score policy/bits, complete ordered fields)` and cursor presence. If a cursor exists, assert actual snapshot binding, request's demand/query/sort fingerprint, exact last key, literal sort tuple, and `last_score`. Compare fingerprints to the validated request using the existing helper; A03's independently frozen golden values remain the independent fingerprint proof. Do not derive expected tuple/fields from the returned hit.

For CountOnly: exact count, `hits.is_empty()`, `next_cursor.is_none()`, expected identity and aggregation policy. For explicit-sort NoScores: every score is None. For Legacy: use exact scalar f64 bits in UnifiedResponse; use the prescribed f32 conversion in public batch responses. Within the same owner/request/mode, warm-repeat responses must be fully equal. Across demands or separately created owners, compare literal content and their own binding expectations rather than requiring opaque token equality.

Use D-only helpers taking expected literals/identity/request as parameters. A helper must perform assertions, not issue extra searches. Do not reuse one whose sole oracle is the actual response length or a second production result.

## 4. F1 — Restore the missing adversarial cases

### 4.1 S01: real invalid dictionary df, ordinary admission, exact later error

Edit only `score.rs::tests::perf07d_s01_live_summary_and_strict_cardinality` and a local D test helper. Keep the valid golden/norm/mask rows. Delete the block that constructs an inconsistent `SnapshotLiveSummary { n: 1, ... }` over a two-live-slot view.

The fixed source admits this real dictionary mutation at ordinary reader open; it rejects the mismatch when the postings block is opened. No conditional fake-summary alternative is authorized.

1. Start with the existing `golden.seg` bytes. Resolve the real `title` field ID and the `hello` dictionary entry. Assert original df2 and retain offset/length.
2. Decode the Dictionary section using `DictionaryReader::new(body, &SegmentLimits::default())`. Clone `fields()`, find exactly that field/entry, change only `doc_freq` from2 to3, and call `segment::dictionary::encode_dictionary`.
3. Rebuild using a D-local copy of the existing `ContainerBuilder` pattern in `execute.rs::c2_physical_tests::rebuild_with`. Preserve document count, all required/optional features, section order/kind/flags/aux and every non-Dictionary body. This is test fixture construction; do not expose a production mutation API.
4. Require ordinary `SegmentReader::open` success, document count2, `hello` df3, and unchanged postings extent. Derive the summary through `prepare_live_summary` from `LiveDocsView::from_test_flags(Rc::new(vec![true,true]))`; require n2 and `verified_segment_live_count(0,2)==2`.
5. Reset observations and call actual `exact_term_doc_frequency` with this reader/view/summary. Require `Ok(None)`, strict-df calls1, and seven score counters zero. No fabricated summary, injected error, or replacement cardinality helper.
6. On an ordinary separate probe, `reader.postings(field_id,"hello")` must fail at **open**, with exactly:

   ```rust
   SegmentError::Corrupt {
       context: "postings",
       detail: "dictionary doc_freq does not match posting count".to_owned(),
   }
   ```

7. The original df2 reader with the same real two-live-slot summary is the valid control and returns `Some(2)`.

Record the mutated dictionary values, unchanged extent and successful reader admission. A different admission/outcome at pinned source indicates a fixture/implementation discrepancy: retain evidence and use D07; do not replace the test with an arithmetic-only check.

### 4.2 X01: complete unscored evaluator, allocation and ledger proof

Use existing `execute.rs::c2_physical_tests::{index(8), strict_inputs, make_meter, rebuild_with}` and private ledger fields. `strict_inputs` itself computes statistics: complete setup and any scored reference **before** the measured reset. Preserve existing zero-live, shape, and generic/strict cases, and make every target attempt independently observed.

Before each unscored invocation, reset D/IDF/C3 score observers, scorer-call observers, postings handoff and physical C2 observations. Immediately afterward assert the complete seven zeros, both generic/single-term scorer counts0, and `budget.segment_entries == 0`, `segment_bytes == 0`, `global_bytes == 0`. Check exact existing shape-error details in the malformed-shape rows; do not accept any `CorruptIndex` indiscriminately.

| Row | Fixed inputs / result | Work and accounting oracle |
|---|---|---|
| Zero effective-live | Eight real frequency1 postings, mask all false; no callbacks | All eight postings validated; work16; zero ledger balances |
| Three-live strict | Mask `[true,true,true,false,false,false,false,false]`; ids0,1,2; each callback reports matched_count3 | Physical postings8; work19 =16+3; one posting move; zero rejection fallback/converted rows; callbacks3 |
| Three-live generic | Same mask; `evaluate_lexical_unscored_with`, `typed_examination=false`, `postings_candidate_eligible=true`, accepting predicate | Exact cap9 candidate entries /384 bytes; rows `(0,+0.0),(1,+0.0),(2,+0.0)` with each score carrier bits0; work19; zero retained balances |
| Scored control, prepared before unscored interval | Same IDs and original score oracle | If separately observed after prepared stats, score tuple `(0,0,0,0,3,0,3)`; never include this interval in the unscored tuple |
| Late corrupt frequency | Eight live, final doc7 frequency0; deliberately failing callback | Exact ZeroFrequency7 wins, callbacks0, moves0; work14; no retained balances; same budget reusable |

The exact generic cap derives from leaf3×16=48, matched3×48=144, result3×64=192: entries9, bytes384. Keep unrelated limits permissive. Do not substitute the existing generous `make_budget` for this row or change the virtual admission quantities.

**Late-corruption recipe:** resolve pristine `grp/common` extent and assert df8. Before mutation require payload length63, header `[7,1,8,8,8,8,40]`, document bytes `[7..15]` equal0 then seven1s, frequencies `[15..23]` eight1s, and unchanged positions `[23..63]`. Change only `body[postings_offset+22]` from1 to0 with `rebuild_with(..., SectionKind::Postings, ...)`. Require exactly one changed byte and unchanged lengths. Ordinary reader admission succeeds. A separate unmetered DocFreq probe returns docs0–6/frequency1 then exact `SegmentError::ZeroFrequency { doc_id: 7 }`.

Prepare leaves/expansion using pristine data, derive the corrupt reader's all-live summary normally, and invoke actual `visit_strict_term_unscored_with`. Its callback increments a local counter and would return `SearchError::CorruptIndex { detail: "X01 callback must not win".to_owned() }` using the current variant shape. Require the outer error `SearchError::Segment(ZeroFrequency { doc_id: 7 })` and counter0. Reuse the **same** budget for `SegmentCandidateLedger::new`, `reserve(1,16)`, `release(1,16)`, `finish()`; require all balances0. This is a genuine decoder-before-callback check.

**Allocation proof:** actual strict unscored execution requires `postings_moves()==1`, `postings_rejection_fallbacks()==0`, `converted_rows()==0`, callbacks3. Do not use `inplace_preserved()` for NoScores; its hooks are eager-scoring-only. Add a separate labelled shared-helper probe: real `build_leaf_data` for the three-live mask; capture the sole term Vec pointer/capacity; call actual `take_strict_one_term_postings(&mut leaf_data,false)`; require unchanged pointer/capacity, exact `[(0,1),(1,1),(2,1)]`, and empty source Vec. Drop both buffers, release the returned leaf charges3/48, finish/drop the ledger, require zero balances. Describe this accurately as a direct shared move-primitive proof combined with end-to-end move counters, not an end-to-end pointer observation.

### 4.3 Q02: restore the exact 24-search schedule

Keep K3, doc_id ASC and full `[doc_id,body,n]` projection. Use `documents(M)`/`other_documents(2,M)` with **grp/common**, not the current body-term substitute. Every response gets §3's full oracle and immediately captured route/score counts.

| Block | Fixed attempts | Required route/result |
|---|---:|---|
| M=0,1,3,4,5, each Legacy then NoScores | 10 | One-commit identity Some(1)/0; n=M+2, df=M, tf1, dl=avgdl1; literal keys0..min(M,3); strict only M5, generic at M4=K+1; NoScores score tuple0 and strict-df proof count1 |
| Real delete mask and held PIT | 4 | Original10 common keys; delete0..5 and commit; new Some(2)/0 total4 keys6,7,8 at K3, generic; old Some(1)/0 total10 keys0,1,2, strict; each owner also CountOnly with same total, no strict proof/ordinal/candidate work |
| Five independent M12 controls + one comparison each | 10 | Total12, keys0,1,2, complete continuation/fields, no scores; controls below |

Native M12 controls use fresh one-segment `documents(12)` and `grp/common`. Native identity Some(1)/0. Copied B1 snapshots use None/0 and their own snapshot bindings. The five controls are independent, not a cross-product.

1. **ForceLegacy:** reset, then arm `c2_observation::ForceLegacy::apply()`. The request uses the generic scoreless route. Drop control; reset and repeat on the same snapshot, requiring strict route and identical same-mode response.
2. **B forced validation:** before measured requests, ordinary DocFreq traversal of grp/common through terminal EOF on the same owner primes certification. Drop traversal, reset, then arm `perf07b_observation::ForceValidationGuard::arm()`. Forced request: position_varints60, position_bytes60. Drop guard; reset and repeat on that owner: both0 plus a cache hit. Record the complete B Counts object for both; do not infer cache use from elapsed time.
3. **C forced local:** prime `prepared_effective_live_docs(0,&guard)` on the real owner. Drop setup handles as allowed by ownership, reset, then `ForceCLocal::install()`. Forced `(decode_flags,intersection_flags,summary_scan_flags)=(12,0,0)`; normal same-owner comparison `(0,0,0)`; complete same-mode response equal.
4. **Actual B1 ResourceBudget refusal:** copy the committed M12 container using `CopiedSegment::parse`. Create a fresh permissive `p07a_snapshot` with metadata cap256MiB; acquire its real guard and prepare effective live docs once, with no query/postings/key/ordinal setup. Measure actual retained U via `metadata_used()` and actual physical live-cache retained capacity. Obtain `metadata_budget_handle()`, read its actual cap, reserve exactly `cap-U` through `MetadataMeter::reserve`, and assert usage==cap. With the admitted guard invoke real `prepare_keyword_ordinals` for doc_id: exact `NotAvailable(ResourceBudget)`. Drop pressure, assert usage==U; second real ordinal call remains sticky ResourceBudget and usageU. Drop temporary setup handles, reset; primary NoScores succeeds with B2 preparations1/fallbacks1/Ready0 and generic route. Healthy comparison uses a **new identical permissive snapshot**, producing Ready and strict execution. Never set reader cap=U: construction peaks above retained U. Do not discover/tune a limit from a failed search or replace refusal with ForceLegacy.
5. **Actual B3 allocation refusal:** fresh native M12 with existing `linear_config()`; exact-set configuration is forbidden for this row because it bypasses the intended key-directory binding. Reset, create `B3ProbeReset::new()`, install the existing `BeforeHashAllocation` callback returning `RefuseAllocation`, with the existing `Rc<Cell<usize>>` fired counter. Primary must show fired1/build_attempts1/directory_builds0/preflight_fallbacks1, owned fallback segments `[0]`, strict route1/evaluator1/callbacks12. Drop/reset the probe. Healthy comparison uses a **new identical native owner**, same linear config, ordinary successful directory build and complete literal response; refusal is sticky on the first owner.

Print/retain the actual search count24, each control's captured observations, B1 U/cap/pressure/capacity/usage transitions, and B3 fired/build/fallback values. Enumerate certification/live/reader/two-ordinal setup probes separately. Do not claim24 because a loop bound says24; increment a request counter at each actual search and require the intended category counts10+4+10.

### 4.4 Q06: restore real-byte probes, competing-error precedence, and 38 searches

Preserve the existing32-document native copied-container corpus: common docs0–29, nonmatches30/31, K3, doc29 outside winners. Build checksummed mutations using existing U12 helpers. Each distinct mutated container gets an ordinary unmetered probe on a **different owner** from the query snapshot. Probe frequency/position/key/column faults at their actual ordinary boundary; never reuse a warmed probe owner to prove a query's cold validation.

| Category | NoScores and CountOnly attempts | Exact oracle |
|---|---:|---|
| F: doc29 frequency0 | 2 attempts per mode +1 pristine recovery per mode | `SearchError::Segment(ZeroFrequency { doc_id:29 })` |
| P: doc29 position length0 | same | `SearchError::Segment(Corrupt { context:"postings", detail:"zero position length" })` |
| F+D: F plus lazy invalid UTF-8 key0 | same | F wins before any candidate/key callback |
| P+D: P plus lazy invalid UTF-8 key0 | same | P wins before any candidate/key callback |
| Eager malformed Keyword column + **P+D** | 1 primary +1 recovery per mode | `SearchError::Index(IndexError::Segment(InvalidUtf8 { context:"keyword" }))`; zero postings/candidate work |
| Occurrence cap5 + P | 1 primary +1 recovery per mode | exact `ResourceLimit { limit:5, requested:6 }`; position_varints30 |
| P + absent term query | 1 primary +1 recovery per mode | Successful complete empty response; bad unqueried postings untouched |
| Valid phrase, NoScores cold then warm | 2 total | Literal phrase hits/full fields; **positive actual positional reads and bytes on both** |

Total: first block16 primary+8 recovery=24; competing block6 primary+6 recovery=12; phrase2; **38 searches**. Ordinary probes are separate. The existing malformed-column row must include lazy D too. Add the missing two cap primaries and six immediate competing recoveries; do not obtain38 by adding unrelated requests.

For each failing queried-postings attempt, capture complete B Counts before recovery: no `fully_validated_finishes`, `inserted_keys`, or new cache admission attributable to that incomplete cursor; no candidate/key callbacks; zero seven-element BM25 tuple. Do not assert that no byte was read: the exact required read boundary is part of the test. F/P must win over the later key fault. CountOnly's eager column-admission error is preserved even though it does not sort.

For every pristine recovery use the same request shape/high limits appropriate to that row and the complete native/copy identity oracle. Phrase success alone does not prove positional work: explicitly assert captured B positional counters >0 on cold and warm Full traversal. No new certificate/reader-validation policy is authorized.

### 4.5 Q07: real normless unrelated corruption and unchanged siblings

Preserve the current two native six-document segments and their copied legacy/normed/mixed topologies. Removing norms means removing exactly one `SectionKind::FieldNorms` section **and** exactly one `(FEATURE_FIELD_NORMS,1)` requirement; preserve every other feature/section flag/aux/body/count and rebuild descriptors/checksums. Require ordinary reader admission and `field_norms().is_none()` only for the first copy; second remains byte-identical with Some(norms).

For the nine topology searches (three modes × three topologies), strengthen to complete literals: legacy-only keys0..5,total6; normed-only6..11,total6; mixed0..11,total12; hit-bearing ASC K3/full projection; copied snapshot identity None/0. Legacy scalar tf1, df=n, dl=avgdl1. Legacy-only/mixed show actual reconstruction; every new-mode attempt has seven zeros. Assert complete continuations, not merely totals and key prefixes.

Keep the six `INJECTED_SHARED_STATS` attempts on healthy native data, two faults × three modes. Exact Legacy errors:

| Fault | Exact existing error detail |
|---|---|
| `DfAboveN` | `InvalidScore`: `document frequency exceeds the live-document count` |
| `MissingIdf` | `CorruptIndex`: `prepared BM25 IDF missing for valid term` |

Use current variant fields as already asserted by the earlier C3 tests; no union of accepted errors. NoScores and CountOnly require complete literal successful responses and seven zeros, not `is_ok()`.

**Add the omitted real-byte boundary, exactly three query attempts:** use the native32-document U12 corpus, remove FieldNorms and its required feature together, then apply `u12_corrupt_final_posting` to common so doc29 frequency becomes0. Rebuild checksums/meta. Separate ordinary probes prove admission, common→ZeroFrequency29, and other→docs30/31/frequency1 then EOF. Independent query snapshots of these bytes all query **grp/other**:

1. Legacy fails exact `SearchError::Segment(ZeroFrequency { doc_id:29 })` while reconstructing the whole grp field's length map.
2. NoScores ASC K3 succeeds: literal keys30/31, total2, full `[doc_id,body,n]`, scoresNone, no cursor, copied identity None/0; seven zeros. The corrupt common list stays unread.
3. CountOnly succeeds: total2, empty hits/cursor, no aggregation, same identity; seven zeros and no common-list reads.

Do not replace this boundary with a stats injection or absent query. The term “unrelated corruption” here means a checksummed, reader-admitted list required by Legacy reconstruction but not by new-mode membership; ordinary eager reader validation is unchanged.

Direct sibling controls are prescribed in §5.7. Finish with complete `UnifiedResponse` equality between default and explicit Legacy on the same native request, including identity, aggregation and token. No demand parameter may be added to sibling APIs.

## 5. F2 — Complete query, cancellation, output, and batch oracles

### 5.1 Q01: 100 requests with independent output and work proof

Retain the two-commit20-document corpus and existing ten query rows. Every document has grp/common, n=i, nine-byte key/doc_id `doc%06d`; even body `alpha beta`, odd `gamma delta`. Projection `[doc_id,body,n]`, K3, explicit doc_id ASC/DESC. Known identity Some(2)/0.

| Row | Query | Literal matches | Legacy scalar facts |
|---:|---|---|---|
| 1 | grp/common | 0..19 | tf1,df20,n20,dl1,avgdl1 |
| 2 | body/alpha | evens0..18 | tf1,df10,n20,dl2,avgdl2 |
| 3 | phrase alpha beta | evens0..18 | Two previous term contributions added in the frozen order |
| 4 | phrase beta alpha | empty | No hits; preparation may occur |
| 5 | prefix body/alp | evens0..18 | Same scalar as alpha |
| 6 | Or(alpha,gamma) | 0..19 | Same scalar as alpha per hit |
| 7 | And(alpha,n>=10) | 10,12,14,16,18 | Same scalar as alpha |
| 8 | Not(alpha) | odds1..19 | None scores |
| 9 | n>=10 | 10..19 | None scores |
| 10 | MatchAll | 0..19 | None scores |

For each row run exactly Legacy ASC, Legacy DESC, NoScores ASC, NoScores DESC, CountOnly; then repeat the same50 requests on the same snapshot. **Move CountOnly outside the ASC/DESC loop.** Required count50 primary+50 repeat=100, not120.

Use literal membership vectors and existing `perf07d_expected_fields` for all fields. Select first3 in requested direction. Every nonempty continuation carries the last selected key as the one Keyword sort value, own binding/fingerprint, last_scoreNone; present exactly when further results exist. Apply all §3 observations, including positive Legacy controls and seven-zero new modes. Keep each first-pass response indexed by row/mode/direction and assert full repeat equality. Across modes compare content and each public token field while expecting different demand fingerprints. Add per-category counters and assert100; no extra oracle searches.

### 5.2 Q03: literal cursor tuples, complete projection and pre-reader rejection

Keep the existing rank/tag table and six literal orders. Projection `[doc_id,n]`, grp/common, K2, two commits, Some(2)/0,total8. Each sort×Legacy/NoScores has exactly four pages of two hits: 48 page requests,96 hit checks,36 tokens. Legacy score uses tf1,df8,n8,dl1,avgdl1. NoScores scoreNone and seven zeros per page.

`K(x)` below means `SortValue::Value(FieldValue::Keyword(x.to_owned()))`; each tuple is a complete one-element slice.

| Sort / full order | Page1 last key / tuple | Page2 last key / tuple | Page3 last key / tuple | Page4 ending key; no token |
|---|---|---|---|---|
| rank ASC missing-last: 1,2,0,6,5,4,3,7 | 2 / K(a) | 6 / K(z) | 4 / Null | 7 |
| rank DESC missing-last: 5,6,0,1,2,4,3,7 | 6 / K(z) | 1 / K(a) | 4 / Null | 7 |
| rank ASC missing-first: 3,7,4,1,2,0,6,5 | 7 / Missing | 1 / K(a) | 0 / K(b) | 5 |
| rank DESC missing-first: 3,7,4,5,6,0,1,2 | 7 / Missing | 5 / K(é) | 0 / K(b) | 2 |
| tag MIN ASC missing-last: 0,1,2,7,6,4,3,5 | 1 / K(a) | 7 / K(b) | 4 / Null | 5 |
| tag MAX DESC missing-first: 3,5,4,6,1,0,7,2 | 5 / Missing | 6 / K(é) | 0 / K(b) | 2 |

Numbers in the key columns mean literal `doc%06d` keys. Check exact page lengths before zipping. Assert no aggregation, complete fields, snapshot binding/fingerprint and last_scoreNone on every page/token.

Retain exactly two cross-demand rejections using actual first-page tokens: Legacy→NoScores and NoScores→Legacy, exact `CursorSortMismatch`. Capture zero score, positional/live/projection/evaluator operations. Verify source ordering still validates the cursor before plan collection/reader acquisition. Do not invent a total reader-open counter; verification publication count alone is not that counter.

Retain exactly four additional first-page requests (Legacy and NoScores for each), all MatchAll, K3, keys0/1/2, scoresNone, `[doc_id,n]`, total8,Some(2)/0,no aggregation, binding/fingerprint, last_key doc000002,last_scoreNone:

| Sort | Exact continuation tuple |
|---|---|
| `js` ASC with JSON path `$.n` | `[Value(I64(2))]` |
| Geo distance from `GeoPoint::new(1.0,2.0)` ASC | One `Value(F64(d))` with `abs(d-222.25468639007658)<1e-6` metres |

Do not replace the independently derived distance with production haversine or exact bit equality. Q03 total54 attempts =48 pages+2 rejected+4 additions;52 successes,108 hit checks,40 tokens.

### 5.3 Q04: CountOnly aggregation must prove zero scoring too

Keep the nine aggregate requests: three demands×global Count/global Sum(n)/group-by-columnar-n Count+Sum. Query And(alpha,n>=10), matches10/12/14/16/18,total5,Some(2)/0. Use real `search_with_batch_aggregation_retained`, fresh high `BatchExecutionMeter` per attempt and explicit release of returned retained bytes.

For both hit-bearing modes, literal first keys10/12/14 and full `[doc_id,body,n]`, correct score policy and continuation. CountOnly has empty hits/cursor. Global Count=5, Sum=70; grouped result has exactly five ordered n groups10,12,14,16,18, each count1 and sum=n, correct components/encoded key and frequenciesNone. Compare the entire existing aggregation result structure, including absence of unused components/frequencies. Use fixed numeric group expectations; do not compute the oracle through production aggregation.

Move the captured seven-zero assertion to a common branch applying to **both** NoScores and CountOnly, after the hit-policy branch. Legacy positive controls must still show actual scoring.

Retain exactly nine edge/non-access attempts with complete CountOnly shape/identity/aggregationNone and per-request observations:

| Fixture/attempt | Total / result | Identity |
|---|---|---|
| Empty MatchAll | 0 | Some(1)/0: existing `Fixture::new(&[Vec::new()])` performs the first empty commit |
| Native singleton common | 1 | Some(1)/0 |
| Same singleton absent | 0 | Some(1)/0 |
| Real delete singleton, commit and first refresh | 0 | Some(2)/0 |
| Separate singleton upsert grp→other: new MatchAll | 1 | Some(2)/0 |
| Same new common | 0 | Some(2)/0 |
| Held-old common | 1 | Some(1)/0 |
| Copied native32 with lazy bad UTF-8 key0, CountOnly MatchAll | 32; no key/projection work | None/0 |
| Independent query snapshot of same bytes, NoScores MatchAll ASC K3/full projection | exact `SearchError::Segment(InvalidUtf8 { context:"doc key" })` | No partial response |

Before the last pair, a separately counted ordinary reader admits the container and unmetered `doc_keys()` fails exact InvalidUtf8 doc key. Do not use that probe's owner for the query proof. Require zero selected-key/projection observations for the CountOnly primary before the NoScores failure. The fixed32-record mutation helper must never be applied to a12-doc fixture. Q04 remains18 query attempts plus one labelled ordinary key probe.

### 5.4 Q05: the prescribed two-field fixture and exact limits

Replace only Q05's fixture construction; do not change shared `Fixture::new`, `schema`, `document`, `body_documents` or R01. Use a D-local builder with this exact schema:

```rust
let schema = Schema::new(
    vec![
        FieldDefinition::new(
            "body", FieldType::Text, Cardinality::Single,
            FieldOptions::indexed_stored(),
        ).with_analyzer("standard_folded"),
        FieldDefinition::new(
            "doc_id", FieldType::Keyword, Cardinality::Single,
            FieldOptions::new(false, true, true),
        ).with_normalizer("keyword"),
    ],
    None,
).expect("Q05 schema");
```

Create a real `Arc<dyn Directory>` holding `MemoryDirectory`, builtin registry, `Index::create_with_limits(...,index_limits())`. Insert exactly12 documents built directly, with only those two fields. Key/doc_id `doc%06d`; body has `1+i%4` alpha tokens followed by `i%5` gamma tokens joined by one space. Commit once, drop creating writer/index, reopen with `Index::open_existing`, and construct the existing private `Fixture` from those real values. Require generationSome(1),view0,document_count12,segment_count1. Do not call a nine-field document builder against this schema.

NoScores request: body/alpha, doc_id ASC missing-last,K10, exactly `Projection::Fields(["doc_id"])`. CountOnly: `UnifiedRequest::count_only(term_body())`. Use existing default duplicate configuration and budgets.

The complete healthy oracle, applied to **every** successful control, recovery, exact-limit request, cancellation probe and P+1 success, is total12,Some(1)/0,aggregationNone. CountOnly hits empty/cursorNone. NoScores has exactly keys0..9, scoresNone and for each exactly `[ ("doc_id", Single(Keyword(its literal key))) ]`; cursor present, own binding/fingerprint,last_key doc000009,tuple `[Value(Keyword("doc000009"))]`,last_scoreNone. Resolve real `SchemaAnalyzerBindings`/`CodecSchema` once before measured intervals for fingerprint checks.

Use high=1,000,000 for unrelated dimensions. Exact arguments `(entries,bytes,occurrences)`:

| Mode/dimension | One-below | Exact error `(limit,requested)` | At-limit success |
|---|---|---|---|
| NoScores entries | `(35,high,high)` | `(35,36)` | `(36,high,high)` |
| NoScores bytes | `(high,1535,high)` | `(1535,1536)` | `(high,1536,high)` |
| NoScores occurrences | `(high,high,29)` | `(29,30)` | `(high,high,30)` |
| CountOnly entries | `(11,high,high)` | `(11,12)` | `(12,high,high)` |
| CountOnly bytes | `(high,191,high)` | `(191,192)` | `(high,192,high)` |
| CountOnly occurrences | `(high,high,29)` | `(29,30)` | `(high,high,30)` |

One high control per mode; then for each dimension one-below failure, immediate high recovery, exact success. Ten requests per mode,20 total. Assert each actual `ResourceLimit` payload and seven zeros. The values derive from12×16 leaf bytes, plus NoScores12×48 matched and12×64 result bytes; do not adjust the formulas after observing a failure.

### 5.5 Q05: measured cancellation sweeps, exact recovery, retained P

Keep existing `CancelAfter` and `ForceCLocal`, with B already certified on the same owner. Count direct certification probes separately. For each demand independently:

1. A healthy warm request measures P through the existing AtomicU64 poll counter; require1≤P≤4096. Apply the full healthy response oracle.
2. A forced-C-local healthy request must measure the same P and full response.
3. For cancel_at1..=P, execute normal then forced-local with fresh cancellation counters. Each returns exact Cancelled and no response; captured seven score counters0. Same-mode normal/forced counts must agree.
4. At cancel_atP+1 both regimes succeed with full response and zero scoring.
5. Two already-cancelled requests per mode, one normal and one forced, return Cancelled; record their actual observations without asserting a newly invented early poll location.
6. One final healthy recovery, fully checked.

Reset D/IDF/C3 before **each** request, arm controls only after resets, and capture before the next request. Read cancellation counts with `load(Ordering::Relaxed)`; calling `is_cancelled()` to inspect state adds a poll and is prohibited. There are `2P+7` cancellation attempts per mode, so Q05 total is exactly **`34 + 2*(P_NoScores + P_CountOnly)`** including20 limit attempts. Print both actual P values, both derived sweep counts and actual overall request counter. Do not require equality between demands; do not say “measured internally” without retaining the numbers in raw output.

### 5.6 Q08: fix the missing mode and complete concurrent-owner checks

Explicitly set the empty hit-bearing request's demand to NoScores. It currently defaults to Legacy. Keep eight edge attempts: NoScores and CountOnly for empty, singleton-match, singleton-absent, after-real-delete. Totals0/1/0/0; complete fields/score/cursor/identity/aggregation policy. Empty `Fixture::new(&[Vec::new()])` is an actual empty first commit: Some(1)/0, not an uncommitted None generation. Singleton match/absent are Some(1)/0; after delete/commit/first refresh is Some(2)/0. Singleton NoScores uses its existing `[doc_id]` projection: exactly the one literal Keyword field, None score and no cursor.

Keep exactly two workers sharing the existing **one-commit**20-doc snapshot. Each creates its own observation scope/searcher, performs NoScores grp/common ASC K3 followed by CountOnly, then drops its scope. NoScores literal keys0/1/2,total20,complete existing `[doc_id]` projection,scoreNone,own continuation,last-key/Keyword tuple doc000002,Some(1)/0; CountOnly total20,hits0,cursorNone,same identity. Per-request seven zeros. Join both workers; one parent Legacy request must still return correct scalar scores/full response and nonzero real scoring observations without worker leakage. Its grp scalar is tf1,df20,n20,dl=avgdl1. Total13 actual searches:8 edge+4 worker+1 parent. No timing assertion, new lock, or background service.

### 5.7 Q07 direct sibling submatrix

Use the existing healthy native12-document/two-commit Q07 fixture; do not use the corrupted copies. Prescribe five direct sibling attempts plus the existing two Legacy compatibility attempts, and count these separately from the18 topology/fault searches.

| Attempt | Fixed request | Literal oracle |
|---|---|---|
| Lexical | Direct `LexicalSearcher`, grp/common, K3 | Total12; tied-score key order0/1/2; each f64 scalar tf1,df12,n12,dl1,avgdl1, bits `0x3fa414bcc0a3665d`; generationSome(2),view0 |
| Typed page1 | Direct `TypedSearcher`, n>=6, n DESC, K3 | Total6; keys11/10/9; cursor last numeric9/key9 and correct binding |
| Typed page2 | Same typed request after page1 token | Total6; keys8/7/6; no cursor |
| Selection exact | Existing `select_keys`, grp/common, limit12 | Complete lexicographic key set0..11; real statistics still prepared |
| Selection over-limit | Same selection, limit3 | Exact existing `LimitExceeded { limit:3, matched:4 }`; four match callbacks; no partial selected-key result |
| Unified default | Existing default Legacy request on native fixture | Full literal response |
| Unified explicit | Same request with Legacy explicitly assigned | Full response equals preceding default response |

Use the actual current sibling request/result types and existing constructors already exercised by `search::lexical`, `search::typed`, and the selection tests. Typed results do not have a new demand field; do not add one or fabricate a UnifiedResponse projection for a sibling response type. Assert each result's existing fields and typed cursor values. The sibling requests must retain statistics work according to their existing contract; `select_keys` is deliberately not optimized by D. Print Q07 category counts9 topology+6 injected+3 real-byte+7 sibling/compatibility=**25 query/selection attempts**, with ordinary reader probes excluded.

Exact APIs and additional oracles for this submatrix:

- Lexical: `LexicalSearcher::new(&native.snapshot,&native.schema,&native.registry,SearchLimits::default()).search(&term_common(),TopK::new(3).expect("K"),&Budgets::new(),&NeverCancel)`. The direct response has no cursor/projection members. Score tuple `(1,1,2,0,12,1,12)`, strict_df_calls0.
- Typed: `TypedSearcher::new(&native.snapshot,&native.schema,SearchLimits::default())` with `TypedSearchRequest { query: Range(n, Included(I64(6)), Unbounded), sort: Sort::new(vec![SortField::new("n",Desc)]), top_k: TopK::new(3).expect("K"), after: None, primary_time_field: None }` using current enum syntax. Each hit's sort_values is exactly its literal I64 n. Both pages Some(2)/0 and diagnostics `{ segments_considered:2, segments_skipped_by_time:0, live_documents_examined:12, matching_documents:6 }`. Score tuple seven zeros, strict_df_calls0 per page. Use the actual first token for page2; TypedCursor has no public fingerprint accessor, so do not change visibility. TypedHit has no score/projection members.
- Selection: `native.searcher(SearchLimits::default(),TopKDuplicateConfig::default()).select_keys(&term_common(),limit,&Budgets::new(),&NeverCancel)`. At12 require `Ok(CompleteKeySelection::Complete(literal_keys))`; at3 require **`Ok(CompleteKeySelection::LimitExceeded { limit:3,matched:4 })`**, not a SearchError. Reset `execute::test_observation` per call; match callbacks12/4 respectively. Each score tuple is `(1,1,2,0,0,1,0)`, strict_df_calls0: FD-04 preparation remains even for over-limit selection.
- Default/explicit Unified: retain existing grp/common,doc_id ASC,K3,projection exactly `[doc_id]`,no input token. Both Some(2)/0,total12,keys0/1/2,score bits0x3fa414bcc0a3665d,aggregationNone; cursor at doc000002/Keyword tuple,own binding,last_scoreNone. Each score tuple `(1,1,2,0,3,1,3)`, strict_df_calls0. Do not install ForceLegacy/ForceEager. Compare whole responses after both literal checks.

Prepare every fixture before its observer reset and ensure all injected-stat guards have dropped before this submatrix. The25 total comprises23 search API calls plus2 selection calls; do not report25 UnifiedSearcher calls.

### 5.8 B01: exact public scores, projection and memory handoff

Preserve the existing D three-field batch fixture and request/policy helpers; they already match the approved two-commit20-document corpus. Strengthen `perf07d_batch_verify` and the existing B01 body.

Four ordinary five-slot batches, in order: high response limit1,000,000,000; exact R; R−1; high recovery. Slots remain: Legacy alpha; NoScores alpha; CountOnly alpha+Count; invalid NoScores positive lexical/empty sort; CountOnly MatchAll. Assert exactly five outcomes each time.

| Slot | Complete result |
|---:|---|
| 0 Legacy | Total10; keys0/2/4; full ordered `[doc_id,body,n]`, body `alpha beta`, n=i; each public f32 score bits **`0x3f317218`**; no public cursor in unpinned batch; aggregationNone |
| 1 NoScores | Same count/keys/full fields; every scoreNone; no cursor; aggregationNone |
| 2 Count+Count | Total10; no hits/cursor; one aggregation group key `[0]`, components empty, metrics `[Count(10)]`, frequenciesNone |
| 3 Invalid demand | Exact `InvalidDemandCombination` reason `no-scores requires an explicit sort for positive lexical queries`; no successful payload |
| 4 Count MatchAll | Total20; no hits/cursor/aggregation; at R−1 **only this slot** becomes `BudgetExceeded { kind: BatchResponseBytes }` |

The independent Legacy scalar is `(1+(20-10+0.5)/(10+0.5)).ln() * (1*(1.2+1)) / (1+1.2*(1-0.75+0.75*2/2))`, evaluated as f64 then cast to f32. Assert the oracle's cast bits0x3f317218 and each actual hit's bits. Do not accept merely `is_some()` or compute expected values via production scoring.

Measure `F=size_of::<FieldValues>() as u64` in the Rust process. Keep these formulas, without tuning:

| Component | Logical bytes |
|---|---:|
| Three projected fields | `(75+F)+(74+F)+(65+F)` |
| One hit including key/score allowance | `255+3F` |
| Each three-hit response | **`797+9F`** |
| CountOnly+Count | **121** =32 response+89 aggregation |
| CountOnly MatchAll | 32 |
| Invalid slot | 0 |
| Complete successful five-slot ceiling | **`R=1747+18F`** |

Print actual F, hit-slot bytes,121,R and each run's asserted five-slot outcome vector. Preserve all policy dimensions: QueriesPerBatch64, BatchAggregate2^32, BatchMemoryBytes2^30, specified response ceiling.

Within B01, private `execute_slot` checks use fresh high `BatchExecutionMeter`, contextNone, first NoScores then CountOnly+Count. Full response assertions apply. Require retained bytes equal independent797+9F or121, memory delta equal retained, and production `response_bytes` equal that independent amount; release retained and require current memory0. Add the missing invalid-demand `execute_slot` attempt with default empty sort, positive alpha and NoScores: exact N2 error, unchanged current memory and value0. This is four public batches plus three private slot calls, labelled separately; no added test bodies.

### 5.9 B02: the actual eleven-call pinned schedule

Retain real `execute_batch_pinned` through `perf07d_pinned`, fixed now1000µs/deadline10000µs, existing high policy and empty capabilities. Every query's own `pit` field remains None and inherits the shared retained PitHandle. Save a clone of call1's NoScores token; remove the redundant `first_no_scores` query. Retain the original PIT through mutation/reopen rather than pinning a replacement old handle.

| Call | Request/context | Exact result |
|---:|---|---|
| 1 | Original PIT, NoScores alpha first page | keys0/2/4; token at4 |
| 2 | Same after call1 | keys6/8/10; token at10 |
| 3 | Same after call2 | keys12/14/16; token at16 |
| 4 | Same after call3 | key18; no token |
| 5 | Original PIT, Legacy first page | keys0/2/4; public f32 bits0x3f317218; token at4 |
| 6 | NoScores + call5 Legacy token | per-slot exact CursorSortMismatch |
| 7 | Legacy + saved call1 token | per-slot exact CursorSortMismatch |
| 8 | canonical CountOnly + returned token | per-slot InvalidDemandCombination reason `count-only does not accept a cursor` |
| — | Real writer delete0 + upsert2 body→`gamma delta`, one commit | No query counted |
| 9 | Original PIT, CountOnly alpha | total10; empty hits/cursor/aggregation |
| — | Reopen same directory, new PIT | No query counted |
| 10 | Fresh PIT, CountOnly alpha | total8; empty hits/cursor/aggregation |
| 11 | Fresh PIT, valid NoScores + saved old call1 token | per-slot exact **CursorPitMismatch** |

Each successful page has total10, exact page length3/3/3/1, complete ordered projection with body `alpha beta`, literal n/doc_id, scoreNone for NoScores and no aggregation. Each public cursor from1/2/3/5 has pit id of the retained original handle, exact sort, expires_at10000µs, correct last key, and `continuation_v1()` with snapshot_binding matching that PIT, relevance_bitsNone and exactly one `CursorAtom::Keyword(last_key)`. Check internal conversion/fingerprint against the real request/codec; NoScores fingerprints agree and differ from Legacy.

Assert original PIT generationSome(2),view0,document_count20 before and after mutation. Fresh PIT generationSome(3),view0,document_count19 and distinct binding. Public SearchResponse has no generation/view fields; check identity through its PitHandle. Call11 must inherit fresh shared PIT with `request.pit=None`; setting an old explicit request PIT would test envelope `ConflictingPit`, the wrong boundary. Count and print exactly11 calls with labelled rows.

## 6. F3 — Complete both real-boundary oracles without changing topology

Edit only D-specific bodies/helpers in the two existing integration files. Original B/C helpers, tests, assertions and evidence stay byte-identical. Reuse their existing pure input-derived body/scalar helpers read-only. Do not expose library cfg(test) counters to integration builds; structural-work proof is supplied by the library suite, while these tests exercise real public responses, storage and provider counts.

### 6.1 Common fixed eight phases

Keep the existing sequence: (1) old first, (2) old repeat, (3) mutated first, (4) mutated repeat, (5) held-old after mutation, (6) compacted genuinely cold first, (7) compacted repeat, (8) held-old after compaction. Each phase runs NoScores alpha and beta walks, then canonical CountOnly alpha/beta. Only phases1/3/6 add one Legacy alpha first-page control, **after** the new-mode requests. Preserve held owners until phase8.

Every successful response must check total, literal phase identity, aggregation absence, exact page length/keys, complete ordered projected values and score policy. Every token must check presence at that exact page, binding, last key, literal sort tuple and last_scoreNone. No adaptive cursor-terminated loop. Increment per-hit/cursor evidence counters only after the complete check passes, including Legacy controls.

### 6.2 Filesystem I01

Preserve `reopen_scoring_corpus("perf07d-i01",9,4)`: its argument4 is the split point, so this creates **two** committed segments, old generation2/view0. Old alpha keys s0000..s0008; beta empty. Input tf `[1,2,3,4,1,2,3,4,1]`, lengths `[1,3,5,7,5,2,4,6,4]`, total length37,n9,alpha df9.

Real mutations stay delete s0001/s0004/s0007, upsert s0003 body→`beta beta`, insert scoring document9, commit/first refresh. New generation3/view0,document_count7; alpha keys s0000/s0002/s0005/s0006/s0008/s0009,total6; beta s0003,total1; total field length24,n7,alpha df6. Actual local compaction publishes generation4; subsequent mutation-free commit is a local no-op; fresh FsDirectory opener is generation4/view0,one segment,seven documents. Keep actual local compaction/reopen assertions.

Extend only `D01Ctx` with literal expected generation/view and a `mutated` flag. Old contexts use2/0/false, new3/0/true, compacted4/0/true. Assert snapshot identity once against these literals and every response against those expected values.

Replace `d01_walk`'s `loop`/20-page cap with `expected_keys.len().div_ceil(3).max(1)` fixed iterations. For page index p, expect the exact slice `[3p..min(3p+3,len)]`, including zero hits for the empty walk. Token exists iff p+1<page_count; final token absent. A present token has last literal key and `[SortValue::Value(FieldValue::Keyword(last_key))]`.

The entire ordered field vector for each expected key is:

```text
[("doc_id", Single(Keyword(literal_key))),
 ("body",   Single(Text(expected_body)))]
```

`expected_body` is `beta beta` only for mutated s0003, otherwise existing input-derived `scoring_body(index)` from the literal key's declared index. It must not be read from the returned hit or stored reader. Keep no-score None assertions.

Strengthen `d01_legacy_control` to the same full metadata/projection/token oracle, plus original scalar score bits: old alpha first keys0/1/2,total9,df9,n9,length37; new/compacted alpha first0/2/5,total6,df6,n7,length24. Each has three hits and a token. Move the three per-hit increments into the helper after full assertions; remove unconditional caller `c.hits += 3` so no double counting occurs. All response counts remain unchanged.

### 6.3 RustFS RF01

Preserve real S3 adapter→pinned RustFS, fresh workspace cold bootstraps, request-counting provider wrapper and exact writer topology:

| Owner | Literal documents / identity |
|---|---|
| Old g1/view0 | a title `alpha`,n1; b `alpha alpha`,n2; c `beta`,n3; total3,length4 |
| Mutated g2/view0 | a `beta beta`,n1; c `beta`,n3; d `alpha alpha alpha`,n4; total3,length6 |
| Local compact g3 | non-no-op,segments_merged2,documents3,one output segment |
| Tombstone publish g4 | absent key `perf07d-rf01-absent-publish`, Delete intent,revision1,not replayed; remote commit non-no-op,documents0,segments_added0 |
| Cold g4/view0 | workspace nonexistent before open; one segment/three documents; same visible corpus as g2 |

Do not replace compaction with another reopen or alter the separately deferred remote mutation-free publication behavior.

Existing D NoScores walks already check complete projection values. Add the missing explicit per-page continuation presence check, using expected-pages arithmetic; all tokens must be present before the last page and absent on the last. Keep exact key slices, fields `perf07c_rf01_fields(title,n)` from literal expected rows, scoreNone, generation/view and n-sort tuple. Reuse the unchanged pure fields helper; do not edit it.

Add generation/view assertions to `perf07d_rf01_count`: phase snapshots are explicitly asserted g1/0, g2/0 or g4/0 before passing to it. Keep empty hits/cursor/aggregation assertions.

Replace the three incomplete inline Legacy checks with one D-only full-response helper or equivalent explicit assertions. Old first control uses alpha,K1,n ASC: one hit a, full title/n/tag projection, scalar `perf07b_oracle(1,1,2,3,4)`,total2,g1/0,aggregationNone, token at a with `[Value(I64(1))]`,own binding,last_scoreNone. New/compacted controls: one hit **d**, complete `alpha alpha alpha`/n4/tag t4 fields, scalar `perf07b_oracle(3,3,1,3,6)`,total1,g2/0 or g4/0,aggregationNone,**no cursor**. Assert the key before indexing fields; count the hit after the whole oracle passes.

Keep measured provider repeat pairs old1→1,new2→2,compacted1→1, and old first-page NoScores token→new snapshot exact CursorPitMismatch. Keep provider measurements at their original boundary, after each phase's prescribed calls.

### 6.4 Required final integration totals

| Actual evidence | I01 | RF01 |
|---|---:|---:|
| NoScores successful queries | 28 | 20 |
| CountOnly successful queries | 16 | 16 |
| Legacy successful controls | 3 | 3 |
| All successes | **47** | **39** |
| Complete checked hits | **73** | **27** |
| NoScores tokens | 12 | 4 |
| Legacy tokens | 3 | 1 |
| Exact stale-token failures | 1 | 1 |
| All attempts including stale | **48** | **40** |

Print one final named line per body with all actual totals and RF provider pairs. Same-owner repeated response pages remain fully equal. No extra diagnostic searches are authorized inside these schedules. Preserve exact-owner cleanup after all readers/PITs/indexes drop.

For filesystem D I01, add explicit D-only teardown after phase8 and all assertions: end the scopes/uses of D01Ctx borrows; drop old/new/compacted snapshots, old PIT, original index and reopened index owners; call `std::fs::remove_dir_all(temp.path())` with a failure message containing that exact path. Do not edit the shared `TempDir` helper. Its existing Drop ignores removal errors, so relying on it alone does not satisfy the required surfaced-cleanup contract; after successful explicit removal its unchanged destructor may harmlessly run. RustFS already has contextual explicit removal after owner drops; preserve it.

## 7. F4 — Canonical one-file selected-probe lock repair

### 7.1 Diagnosis and explicit exception

At `BASE_D` and `FIX_BASE`, production `crates/quervant-core/Cargo.toml` defaults to `stored-lz4` with `lz4_flex = "=0.11.6"`. The separate `benchmarks/pr15i_b/selected_probe/Cargo.lock` still records core→zstd and lacks lz4_flex/twox-hash. This graph drift predates D. It is not merely removal of unused package records. The exact QA18 locked build cannot close while this graph is stale.

This plan authorizes **only** the Appendix A patch. It replaces that one core edge, imports exact existing workspace entries lz4_flex0.11.6 and twox-hash2.1.5, and removes ten now-unreachable zstd build-chain packages. All other pins/checksums remain byte/semantically unchanged, including unicode-security0.1.3 and unicode-script0.5.9. Do not copy the entire adapter lock, use `cargo update`, restore zstd in production, alter feature defaults, or edit a manifest.

| Check | Required value |
|---|---|
| Original lock SHA-256 | `f5732149819eb1b5ea9206c0fd470dadf9fd943ca00c98d96cc6b882c04fbb0e` |
| Patch SHA-256 | `0fb1a71739f7eca6021611b4c4973fdf9dbf1b5c8017b3d89ecad4583c48b1e7` |
| Result lock SHA-256 | `b84b010a4b8245946f114510bf63796273500e5fd984a4c5825e659ae5aa73fb` |
| Lock format | version4 unchanged |
| Packages | 84→76 |
| Removed | cc,find-msvc-tools,getrandom,jobserver,pkg-config,r-efi,shlex,zstd,zstd-safe,zstd-sys |
| Added | lz4_flex0.11.6,twox-hash2.1.5 only |
| Changed retained package | quervant-core only: zstd edge→lz4_flex |

The review checked patch application, TOML syntax, exact graph difference, preservation of all retained pins, and reachability of all76 packages from `pr15i-b-selected-probe`. **Cargo compilation has not been run in the review environment.** Source/graph consistency is not a build pass.

### 7.2 Application and validation

1. Before modification, run the exact QA18 command at clean `FIX_BASE` and at isolated clean `BASE_D`, with immutable recorder receipts. Expect lock-update refusal,exit101; an unrelated compile/network failure is not the same baseline classification.
2. Decode only the Base64 block between Appendix A's exact markers into an ignored task-local patch file using its supplied script. Preserve decoded bytes/newlines and verify the decoded patch hash. Verify old lock hash and `git apply --check`, then apply that patch once. Verify the new lock hash and the graph table above.
3. During development run supported Cargo checks against the changed lock. The final acceptance uses **`--locked`** on stable and MSRV. A missing registry download may be fetched under the prescribed lock; it does not authorize regenerating the graph.
4. Any Cargo request to change this normalized lock, any unrelated pin difference, or any new probe-source/API build error is a scoped HARD STOP for QA18. Preserve the precise error. Do not run unlocked updates to improvise a solution.
5. Include this lock in `FIX_TESTED`, the non-docs blob manifest and all subsequent source-freeze comparisons. `--locked` runs must leave it byte-identical.

## 8. F5 — Evidence recovery, corrections, and truthful closeout

### 8.1 Preserve history; add an explicit correction record

Keep `docs/pr-artifacts/perf-07-d/**` and earlier B/C artifacts byte-identical. Create `docs/pr-artifacts/perf-07-d-f1/evidence/historical-corrections.md` naming each incorrect historical claim, the original source, the observed correction, and the new receipt supporting closure. Link it prominently from the F1 report and dated roadmap subsection. Update the existing PR description in place with current status when delivering; do not rewrite old raw receipts, hashes or commit labels.

Required corrections:

| Historical item | Required truthful correction |
|---|---|
| “All D-introduced gates pass” | Named bodies ran, but F1–F3 cases/assertions were missing; only repaired executed rows close those gates |
| “RED raw receipt under evidence/red” | Raw commit/patch/witness exist; original RED command JSON/raw do not exist in the committed artifact tree |
| QA18 baseline “same command” | Historical prose cited `cargo metadata --locked`, not exact `cargo check --locked`; new baseline receipt must use the exact required command |
| “Superseded diagnostics retained” | Ignored executor target paths are not committed review evidence; recover bytes or explicitly mark them unavailable |
| “Commands on TESTED_D” | 29 final receipts actually attest clean `5e12971…`; non-docs match `5f86bcc…`/`ce9221…`; record both source identity and equivalence |
| `source-identities.tsv` TESTED_D `1c7e0dd…` | Stale superseded identity; final freeze is `5f86bcc…`, actual command identity `5e12971…`; do not edit the old TSV silently |
| Coverage absolute totals | Raw default Lines88,993/missed5,240/94.11%; all-features90,503/missed5,655/93.75%. Old88,995/90,505 totals are wrong by2; Branches unmeasured |
| Q01/X01/Q07 worksheet claims | Original claimed score tuple/late fault/real malformed legacy boundary not actually asserted; now map each to repaired source and executed receipt |
| Q05 P and B01 F/R “internal” values | Retain actual printed P values, F,R and computed request/byte counts; formulas alone do not substitute |
| Old CI pending / RF named line unavailable | Current original-head run46350864949 passed all five jobs; named RF01 line is verified; new-head CI still needs separate proof |
| Decision register superseded final suffix | Identify final-f4 receipts explicitly; retain older suffixes as superseded rather than implying they attest final source |

### 8.2 Recover or reproduce missing historical evidence

First search the coding executor's existing task-owned evidence directories, including its recorded `target/perf07-d-evidence-main/commands`, for original `red-r01` JSON/raw, exact BASE QA18 diagnostics, and pre-f4 failures. Do not delete, rewrite, synthesize or backdate a receipt. For recovered artifacts verify recorded source SHA/tree, argv, actual raw length/hash, exit and selected-test summary; archive under F1 `evidence/recovered-original/` with origin path and recovery time.

If original RED execution bytes cannot be recovered, this amendment authorizes **one separately labelled `REPRODUCED_AT_ARCHIVED_RED` run** in a clean isolated worktree at exact `RED_D`, using the unchanged recorder and exact R01 command from §10. The intended result is successful compilation then one selected/one failed, exit101, first mismatch `(1,1,3)` versus `(0,0,0)` at the original warm-preparation assertion. No changed witness, injected failure or altered environment semantics. Archive replay timestamp and raw/JSON. State that original execution evidence remains unavailable; the immutable source replay closes the current causal test/source gate under this amendment, without proving an unavailable historical timestamp.

The RED commit object and full-index patch are already verified. If a checkout lacks the object, recover it only from the byte-verified committed RED artifacts/normal Git history, reconstruct the archived tree in isolation and verify its exact tree/commit before replay. No guessed reimplementation of RED.

Superseded development logs, if unrecoverable, are an explicitly disclosed historical gap. They do not prevent independent repaired-source acceptance once all current gates actually pass. Do not claim the missing logs were preserved. A missing original receipt is not evidence of flaky or pre-existing behavior; classify only what the recovered/replayed evidence supports.

### 8.3 New measurements and manifest

Retain exact raw output and JSON for every mandatory command and every failed/superseded final freeze. Reuse unchanged original D `record_command.py` (SHA-256 `987e0330a3840c4567176668d4d96c805409ac8b21a762669115870429ff80a7`) and `read_coverage_totals.py`; copy them to the new F1 artifact directory with `cmp` proof. Never relax cleanliness, source identity or overwrite protections.

New measured-values table must include S01 actual df/slots/error; X01 caps/work/ledger/move results; Q01=100; Q02=24 and actual U/capacity/control Counts; Q03=54/52/108/40; Q04=18; actual Q05 P values/formula/attempt total; Q06=38 plus labelled probes; Q07=25; Q08=13; B01 F/R/retention and4 batch+3 slot attempts; B02=11; I01/RF01 complete totals/provider pairs; exact inventories; actual coverage columns; lock hashes/package graph; and the already reviewed original-head CI results. At docs closeout, mark new-head hosted CI pending; its later results belong to the post-head terminal package described below.

Lossless Base64 for whitespace-sensitive raw output is allowed only with an encoding table of decoded byte lengths/SHA-256 and verified round-trip equality. Do not trim, normalize or redact ordinary nonsecret test output and call it raw. Disposable RustFS credentials are the prescribed test strings; do not record real account secrets.

Build the committed `manifest.json` after all pre-head evidence/report files exist, with relative path, actual byte count and SHA-256 for each, excluding the manifest's own self-hash. New-H_FIX CI logs and the terminal receipt are produced after H_FIX exists; retain those under the ignored task evidence directory with a separate post-head manifest. Link their location from committed docs as pending-at-closeout, and publish their actual hashes/URLs in the final response and PR body. Do not claim that post-head bytes are part of the earlier committed manifest or create another docs commit just to chase current-head status. Decode every encoded file and verify the recorder raw hash. The command-source summary must be generated from JSON receipts, not hand-entered role labels. Include a complete invariant→row→source-symbol→receipt map and explicit residual limits.

## 9. Ordered execution and source freeze

### 9.1 Preflight and baseline

1. Read current repository `AGENTS.md`, authoring guide, relevant `ARCHITECTURE.md`, `ROADMAP.md`, `PERF_OPTIMIZATION_ROADMAP.md`, `TESTING.md`, `BENCHMARKING.md`, the original D plan, and this amendment. Fetch main and the existing PR branch; record full refs/tree/status and verify `FIX_BASE`. Do not reset, stash, delete or commit somebody else's work.
2. Use the existing task branch if its tracked worktree is clean and at `FIX_BASE`; otherwise make a task-owned detached worktree at `FIX_BASE`, leaving the original untouched. Record ownership and any pre-existing untracked docs file. A changed PR head triggers D01. No force push or rebase is authorized.
3. Record toolchain versions1.98.1/1.85.0, `cargo llvm-cov`, Python, Git, runtime, and disk usage. Use ordinary approved setup for missing tools; do not replace required local gates with hosted results.
4. Set up the unchanged recorder as in §10.1. On clean `FIX_BASE`, run the D16 serial baseline and physical18 baseline, plus exact QA18 reproduction. These are baseline evidence only; their partial original assertions do not close F1.
5. Obtain exact BASE_D QA18 reproduction in its own clean worktree. Recover/replay historical RED and classify available old artifacts under §8.2. Keep failed/replayed sources separate from current acceptance.
6. Complete the pre-implementation correctness worksheet (§2.5), exact body/allowlist inventories, and decision register. A successful preflight is an automatic transition to implementation, not a permission request.

### 9.2 Test repair and targeted development

Execute in this order, reusing existing helpers and preserving failure evidence:

1. Implement D-only common literal assertions and the reset/capture discipline; complete S01 and X01.
2. Complete Q02/Q06/Q07 adversarial rows and the fixed Q07 sibling submatrix.
3. Complete Q01/Q03/Q04/Q05/Q08 assertions, fixed schedules, local Q05 schema, cancellation measurements, and summary counters.
4. Complete B01/B02 with exact score/projection/retention/token/PIT oracles.
5. Complete D-only I01/RF01 helpers and assertions without altering phase order/topology.
6. Apply and verify canonical lock patch, then run targeted probe build diagnostics.
7. Run narrow affected body checks while developing. Dirty-tree diagnostics do not count as final acceptance. Keep their failure logs labelled as development. Mechanical compile/import/borrow mistakes in these test edits may be corrected against the contract; changed semantics or production defects may not be improvised.
8. Run final formatting, inspect the entire `FIX_BASE` diff and all preserved regions, then commit all test/lock/recorder/plan source inputs. Record the clean commit/tree as **`FIX_TESTED`**. Do not make a documentation commit between this freeze and the accepted command run and then label receipts with the earlier SHA.

### 9.3 Final local acceptance on the actual freeze

Run every §10 final local executable gate on the same clean `FIX_TESTED`: four inventories, D serial/parallel, B/C regressions, physical target, both real RustFS targets, QA01–QA18, selected-probe MSRV and coverage parser. Source comparisons requiring a future H_FIX execute after that commit exists and record their actual identity; they do not masquerade as FIX_TESTED test receipts. Archive actual measured rows, not a hand-transcribed planned table. Preserve ignored default tests as ignored; required ignored real-service bodies must execute with `--ignored`.

If a code/test/lock change is needed afterward, retain the superseded receipts and cause, create a new clean `FIX_TESTED`, and rerun the complete final focused matrix, both integrations, QA01–QA18, probe-msrv, both workspace coverage modes and all four workspace test combinations. This is the required final-source gate for this follow-up. No extra optional test campaign is needed once the prescribed concrete risks are closed.

### 9.4 Closeout and delivery

After final results, write F1 report/corrections/manifest and one dated roadmap subsection. Commit **only docs/evidence** to create `H_FIX`. Prove every non-docs blob, including the normalized standalone lock, identical between `FIX_TESTED` and `H_FIX`. Run whitespace and manifest validation.

Push normally to existing `dev/perf-07-d` only after verifying its remote remains the expected ancestor; update existing PR #138 in place, preserve draft/readiness/base, perform current-head hosted verification (§11), and write a terminal receipt. Do not rewrite failed history, create a second PR, merge, mark ready, or announce performance gains. A hosted blocker is reported accurately while all independent deliverables complete.

## 10. Exact commands, harness, and evidence

### 10.1 Recorder setup

Run from the accepted task worktree. Task variables must not replace HOME/home/CODEX_HOME.

```sh
PERF07DF1_ROOT="$(git rev-parse --show-toplevel)"
PERF07DF1_ARTIFACT="$PERF07DF1_ROOT/docs/pr-artifacts/perf-07-d-f1"
PERF07DF1_EVIDENCE="$PERF07DF1_ROOT/target/perf07-d-f1-evidence-$(date -u +%s)-$$"
mkdir -p "$PERF07DF1_EVIDENCE/commands" "$PERF07DF1_ARTIFACT/evidence/scripts"
cp docs/pr-artifacts/perf-07-d/evidence/scripts/record_command.py \
  "$PERF07DF1_ARTIFACT/evidence/scripts/record_command.py"
cp docs/pr-artifacts/perf-07-d/evidence/scripts/read_coverage_totals.py \
  "$PERF07DF1_ARTIFACT/evidence/scripts/read_coverage_totals.py"
cmp docs/pr-artifacts/perf-07-d/evidence/scripts/record_command.py \
  "$PERF07DF1_ARTIFACT/evidence/scripts/record_command.py"
cmp docs/pr-artifacts/perf-07-d/evidence/scripts/read_coverage_totals.py \
  "$PERF07DF1_ARTIFACT/evidence/scripts/read_coverage_totals.py"

perf07df1_record() {
  PERF07DF1_LABEL="$1"
  shift
  python3 "$PERF07DF1_ARTIFACT/evidence/scripts/record_command.py" \
    --root "$PERF07DF1_ROOT" --out "$PERF07DF1_EVIDENCE/commands" \
    --label "$PERF07DF1_LABEL" -- "$@"
}
```

Copy this complete plan into the F1 artifact path before implementation, without changing its instructions. Use unique receipt labels. Do not overwrite an earlier command/log; a rerun gets a new suffix and a documented supersession relationship. The recorder captures argv, cwd, times, before/after SHA/tree/cleanliness, exit and raw hash. Wrapper exit125/immutable_source_verified=false is not acceptance.

For a different baseline/RED worktree, invoke the **same unchanged recorder** with `--root` set to that worktree, output under a separate labelled subdirectory. Do not modify global task-root variables behind a wrapper's back. Run commands as argv, not a shell string interpreted by the recorder.

### 10.2 Baseline, historical RED, inventories and focused gates

All entries below run through the recorder. Final entries run at `FIX_TESTED`; baseline/replay entries use their explicitly named root/revision.

| Label | Exact command | Required result |
|---|---|---|
| base-d-serial | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=1` | At FIX_BASE:16 selected/pass; baseline only |
| base-physical | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1` | At FIX_BASE:18 pass |
| base-fix-qa18 | `cargo +1.98.1 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | At FIX_BASE: archive actual lock refusal/exit101 |
| base-main-qa18 | Same exact QA18 command | At BASE_D: reproduce same lock refusal/exit101 |
| red-r01-replay | `cargo +1.98.1 test -p quervant-core --lib search::unified::c2_tests::perf07d_r01_no_score_omits_bm25_preparation -- --exact --nocapture --test-threads=1` | Only if original receipt unavailable; exact RED_D; build succeeds,1 selected/failed,exit101,first mismatch `(1,1,3)!=(0,0,0)` |
| inventory-lib | `cargo +1.98.1 test -p quervant-core --lib -- --list` | 1284; exact16 D names |
| inventory-lib-all | `cargo +1.98.1 test -p quervant-core --all-features --lib -- --list` | 1326; same16 D names |
| inventory-fs | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --list` | 18 bodies |
| inventory-rf | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --list` | 5 bodies; listing is not service execution |
| d-serial | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=1` | 16/16; all measured row/count summaries |
| d-parallel | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=8` | Same16/16; scoped observers independent |
| b-regression | `cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --test-threads=8` | Existing20/20 unchanged |
| c-regression | `cargo +1.98.1 test -p quervant-core --lib perf07c_ -- --test-threads=8` | Existing14/14 unchanged |
| physical | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1` | All18 pass; named D I01 complete47/73/15 plus stale1 |

Compare actual fully qualified D names with original plan §7.1 and FIX_BASE's exact set; never count diagnostic substring matches. Normal default library runs retain1283 passes plus1 existing ignored body; do not report the ignored body as passed. No D synchronization change requires a new lock timeout control; B/C's existing lock regressions still execute.

### 10.3 Real pinned RustFS harness

Use the existing authoritative integration tests, real provider adapter, ordinary test-server entrypoint, exact image:

```text
rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
```

Choose available Podman first, otherwise Docker; record version and image inspection. Unique F1 container/bucket names, loopback port19007, no host-data mount. Before launch, bind-test127.0.0.1:19007 with Python socket; if an unowned service holds it, defer this gate without killing it or changing ports. Use disposable credentials from accepted CI:

```sh
PERF07DF1_SERVICE_ID="$(date -u +%s)-$$"
PERF07DF1_CONTAINER="quervant-perf07df1-$PERF07DF1_SERVICE_ID"
PERF07DF1_BUCKET="quervant-perf07df1-$PERF07DF1_SERVICE_ID"
if command -v podman >/dev/null 2>&1; then
  PERF07DF1_RUNTIME=podman
elif command -v docker >/dev/null 2>&1; then
  PERF07DF1_RUNTIME=docker
else
  printf '%s\n' 'BLOCKED: no prescribed runtime'
fi
```

Do not run dependent launch commands if runtime/port preflight is blocked.

```sh
"$PERF07DF1_RUNTIME" run --detach \
  --name "$PERF07DF1_CONTAINER" \
  --publish 127.0.0.1:19007:9000 \
  --env RUSTFS_ACCESS_KEY=quervanttest \
  --env RUSTFS_SECRET_KEY=quervantsecret \
  rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
```

Probe `http://127.0.0.1:19007/health` using `curl --fail --silent --show-error --max-time 2`, at most30 attempts separated by2seconds, stopping at first success. Record actual attempts, runtime/container/image identity and health response. No fake ObjectStore or skipped body substitutes for this gate.

Run serially at `FIX_TESTED`:

```sh
perf07df1_record rustfs-d env \
  QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
  QUERVANT_RUSTFS_REGION=us-east-1 \
  QUERVANT_RUSTFS_BUCKET="$PERF07DF1_BUCKET" \
  QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
  QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
  --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1

perf07df1_record rustfs-regression env \
  QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
  QUERVANT_RUSTFS_REGION=us-east-1 \
  QUERVANT_RUSTFS_BUCKET="$PERF07DF1_BUCKET" \
  QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
  QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
  --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1
```

First target must show5selected/5passed/0ignored, named D RF01 and complete39/27/5/stale1/provider pairs; second1realpass. Archive diagnostics on failure too. Drop all owners, retain logs, remove only the recorded task-owned container. Do not export service settings into unrelated QA or remove foreign data/buckets/services.

### 10.4 Mandatory QA01–QA18 and additional lock compatibility check

Run each through `perf07df1_record` on clean final `FIX_TESTED`, serially with unique labels.

| ID | Exact command | Acceptance |
|---|---|---|
| QA01 | `cargo +1.98.1 fmt --all -- --check` | exit0; no source writes |
| QA02 | `cargo +1.85.0 fmt --all -- --check` | exit0 |
| QA03 | `cargo +1.98.1 clippy --workspace --all-targets -- -D warnings` | exit0 |
| QA04 | `cargo +1.98.1 clippy --workspace --all-targets --all-features -- -D warnings` | exit0 |
| QA05 | `cargo +1.85.0 clippy --workspace --all-targets -- -D warnings` | exit0 |
| QA06 | `cargo +1.85.0 clippy --workspace --all-targets --all-features -- -D warnings` | exit0 |
| QA07 | `cargo +1.98.1 test --workspace --all-targets` | actual per-target counts, no unexpected failures |
| QA08 | `cargo +1.98.1 test --workspace --all-targets --all-features` | same, all features |
| QA09 | `cargo +1.85.0 test --workspace --all-targets` | MSRV default |
| QA10 | `cargo +1.85.0 test --workspace --all-targets --all-features` | MSRV all features |
| QA11 | `cargo +1.98.1 llvm-cov --workspace --all-targets --fail-under-lines 85` | workspace production Lines≥85%, exact total/missed/% |
| QA12 | `cargo +1.98.1 llvm-cov --workspace --all-targets --all-features --fail-under-lines 85` | separately measured Lines≥85% |
| QA13 | `cargo +1.98.1 doc --workspace --no-deps` | exit0 |
| QA14 | `cargo +1.98.1 doc --workspace --all-features --no-deps` | exit0 |
| QA15 | `cargo +1.98.1 bench --workspace --no-run` | compile only; no performance measurements |
| QA16 | `cargo +1.98.1 test --locked --manifest-path benchmarks/pr15d/adapters/quervant/Cargo.toml` | existing6tests pass; preserve adapter lock |
| QA17 | `bash benchmarks/scripts/test-scripts.sh` |108passed/0failed |
| QA18 | `cargo +1.98.1 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | **exit0**, normalized lock remains unchanged |
| probe-msrv | `cargo +1.85.0 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | additional targeted lock compatibility gate, exit0/unchanged lock |

Archive the exact supported toolchain versions. Existing unchanged nonfatal standalone-adapter doc-comment warning is disclosed if present; do not edit that out-of-scope file or call its test command a warnings-denied Clippy pass.

Run the unchanged header-aware parser through the recorder after QA11/QA12:

```sh
perf07df1_record coverage-summary python3 \
  "$PERF07DF1_ARTIFACT/evidence/scripts/read_coverage_totals.py" \
  "$PERF07DF1_EVIDENCE/commands/qa11.raw" \
  "$PERF07DF1_EVIDENCE/commands/qa12.raw"
```

Use actual filenames if a disclosed final suffix is required. Record Lines separately from Regions/Functions. Branches `0 0 -` means unmeasured. No lowered threshold, selective production exclusions, new lint allowance, disabled errors, or assertion-free coverage padding. A changed header requires the matrix's interpretation stop, not a guessed column.

### 10.5 Source and evidence proofs

Before delivery, record and review all of these:

1. Exact seven-path non-docs allowlist; every Rust hunk is in the specified D test/helper regions. All production Rust code and observation semantics identical to `FIX_BASE`.
2. R01 extracted by unique function/attribute anchors remains exactly the archived witness; A01–A03 and all pre-D test bodies/helpers byte-identical. Shared pure helper reuse is permitted; modifications are not.
3. Original D/B/C artifact directories have zero diff. New F1 corrections link to immutable originals.
4. Canonical lock result hash matches §7; final Appendix A patch and applied one-file diff are byte-consistent. No manifest/workspace/adapter lock changes.
5. All final local test/build/coverage command JSONs say actual clean `FIX_TESTED` before and after, `immutable_source_verified=true`, actual argv and exit. Historical/base/RED receipts are separately classified. Post-H_FIX source-comparison/delivery/hosted-observation receipts record actual H_FIX/checkout identities and their observation times; they are separate provenance receipts, not local test receipts.
6. `git diff --name-only FIX_TESTED H_FIX` contains only `docs/`; `git diff FIX_TESTED H_FIX -- . ':(exclude)docs/**'` is empty. Archive non-docs blob IDs for all7 changed paths and a hash of their sorted manifest.
7. `git diff --check` succeeds for FIX_BASE→FIX_TESTED, FIX_TESTED→H_FIX, FIX_BASE→H_FIX, BASE_D→H_FIX and final working tree. Validate archived raw logs by decoding, not by altering their whitespace to silence Git.
8. New manifest/encoding entries all round-trip; every required measured row and case appears in executed raw output and maps to assertions. Count body presence, executed selection, and accepted topology separately.
9. Final adversarial self-review challenges each I1–I9 with the escaping regressions in §2.5 and reports evidence or a concrete residual-risk disposition. “All tests green” alone is not that review.

## 11. Hosted CI, delivery, and terminal receipt

Deliver by normal fast-forward push to the existing branch; then verify PR138 remains open/draft/unmerged and its head equals full `H_FIX`. Prepare the exact PR body locally and update in place using a structured API or `gh pr edit --body-file`; do not replace newlines with literal escape sequences. Do not post additional review comments or send messages to others.

Observe automatically triggered workflows for the **new** head. Inspect `head_sha`, event, run id, jobs, checkout source and conclusions. Preserve the existing workflow triggers; no push-branch trigger, new workflow dispatch, cancellation of required runs, or rerun-to-green is authorized.

Use at most20 observations separated by30seconds, with progress updates between waits. When the bound expires with required work still unavailable/incomplete, preserve actual results as CI_PENDING; do not keep silently polling indefinitely or claim completion. If all jobs finish earlier, stop polling. A completed required failure/cancellation/timeout/action-required or unexpected skip is CI_FAILED, even if another job remains pending; retain each actual conclusion, classify the cause and follow D26B. Fetch the **completed** RustFS job log and require named `perf07d_rf01_real_rustfs_demand_cold_and_pit ... ok` plus5passed/0failed/0ignored and checkout identity. A green job label without the body line is separately unverified if retrieval fails. Missing `--nocapture` is not an explanation for a missing named test line.

For PR merge-ref checkouts, record actual merge SHA/parents/tree and comparison with `H_FIX`; never pretend the job checked out the head directly. If the merge tree is identical, state that verified equivalence. If base docs-only drift changes the tree, prove non-docs equivalence and describe the actual checkout. Production base drift triggers the relevant matrix row. Capture all required Rust CI jobs (`rust`,`msrv`,`rustfs`,`python-benchmark-framework`,`benchmark-adapter-contract`) and report other workflow skips accurately.

Write `PERF07D_F1_TERMINAL_RECEIPT.md` in the task evidence directory **after** the final push/head check and CI observation. Include source SHAs/trees, all gates and status, PR URL/state/head equality, hosted run/job/checkouts, named RF evidence, unresolved decisions, container/worktree cleanup, disk result and pre-head evidence manifest hash. Compute the receipt SHA-256 only after its bytes are final; write that digest in a sidecar and the final response/PR body, never inside the receipt it hashes. This avoids circularly embedding `H_FIX` in its own commit. Provide the actual terminal-package link in final chat/PR body; the committed report contains only the predeclared pending package location. Keep exact post-head bytes available to the user.

Check disk usage at completion. At≥60%, follow repository cleanup instructions only within session-authorized ownership; preserve foreign work/evidence and do not invoke destructive container reset against unowned resources. If unsafe effects cannot be isolated, report the cleanup blocker and complete independent delivery. At<60%, record no cleanup needed. No foreign untracked file is a cleanup target.

## 12. Preauthorized decisions and exception-handling matrix

Evaluate exact triggers before action. When multiple rows apply, the most restrictive relevant invariant wins. **An unlisted semantic or architectural case stops the affected work; no improvisation is authorized.** Independent safe work continues without assuming the unresolved outcome. “Owner” below is the human Quervant reviewer unless marked executor for a fully specified automatic action.

| ID | Observable trigger / source check | Category | Authorized action | Prohibited action | Evidence / affected gates / owner |
|---|---|---|---|---|---|
| D01 | PR head is not exact FIX_BASE before implementation, or unexpected remote update before push | HARD STOP affected branch work | Fetch/read-only inspect; preserve local work; request amendment against new head | Overwrite, force-push, rebase or silently accept new source | Full refs/diff; source/delivery gate; reviewer |
| D02 | Original worktree has foreign tracked/untracked work | AUTO-RESOLVE | Use isolated task-owned detached worktree at FIX_BASE; leave foreign data intact | Stash/reset/clean/commit another task's work | Status/ownership record; executor |
| D03 | Main advanced only in docs; FIX_BASE unchanged | AUTO-RESOLVE | Keep fixed branch base, record drift and hosted checkout/non-docs comparison | Unnecessary rebase or pretending whole trees equal | Main diff/source equivalence; executor |
| D04 | Main has unreviewed non-docs changes affecting merge source | DEFER AND CONTINUE | Complete independent repairs/tests at FIX_BASE; block merge-integration closure pending reviewer decision | Silently incorporate main or claim tested merged production tree | Base diff/dependent hosted gate; reviewer |
| D05 | Routine test-only import/type/borrow/format mistake within allowed D region | AUTO-RESOLVE | Correct mechanically to the exact plan, retain failed diagnostic, continue | Change oracle, fixture semantics, shared helper, production API or lint policy | Error+patch; relevant row; executor |
| D06 | Literal/route/resource/work mismatch after prescribed fixture is verified | HARD STOP affected row | Retain raw assertion and fixture/probe evidence; inspect read-only; continue independent rows | Tune expected values/budgets, omit row or implement unplanned production fix | I1–I7; reviewer |
| D07 | S01 real dictionary mutation or X01 payload differs from exact source recipe | HARD STOP affected row | Verify decoded original metadata/extent and one-byte/change proof | Fake summary, unchecked byte offset, numeric-only substitute | S01/X01; reviewer |
| D08 | Reset would clear an already armed control | AUTO-RESOLVE | Move reset before arm; preserve control's existing semantics and verify fired/route counts | Modify observer/control implementation or omit reset | Measured ordering and counters; executor |
| D09 | B1 retained U/capacity varies but exact cap−U pressure preconditions hold | AUTO-RESOLVE | Use measured U/capacity, exact formula, capture sticky-refusal/recovery results | Hardcode guessed registry size, set reader cap=U, tune from query error | Q02 U/cap/pressure receipts; executor |
| D10 | B1/B3 prescribed control does not fire or condition is not established | HARD STOP that control | Preserve setup/fired observations; complete other controls | Replace with ForceLegacy, erase sticky refusal, change config to bypass path | Q02 acceptance; reviewer |
| D11 | Measured F or cancellation P differs from earlier narrative but satisfies stated range/formula/parity | AUTO-RESOLVE | Record actual F/P and execute exact derived schedule/bounds | Hardcode historical F/P or alter fixed formulas | B01/Q05 raw measurements; executor |
| D12 | Cancellation interrupts CountOnly after partial callbacks | AUTO-RESOLVE | Require Cancelled/no response/zero BM25; record actual partial count | Require successful total on interrupted request or return partial response | Q05 callback/result record; executor |
| D13 | Original RED raw/JSON unavailable after bounded task-evidence search | AUTO-RESOLVE | Immutable RED replay exactly §8.2, mark historical record unavailable | Backdate/fabricate original receipt or change witness | Causal gate with REPRODUCED_AT_ARCHIVED_RED; executor |
| D14 | RED replay does not compile or fails differently/selects wrong count | HARD STOP causal gate | Preserve replay; continue independent current tests | Edit RED, inject failure or call arbitrary failure expected | RED source/test acceptance; reviewer |
| D15 | Superseded historical diagnostic cannot be recovered | AUTO-RESOLVE | Disclose missing original; keep fresh final gates mandatory | Claim it archived or reconstruct purported raw bytes | Historical correction register; executor |
| D16 | Exact original lock hash and Appendix A patch preconditions match | AUTO-RESOLVE | Apply the one canonical lock repair, graph/hash check, locked stable/MSRV builds | Broad update, copy adapter lock or manifest/codec change | QA18/probe-msrv; executor |
| D17 | Canonical lock hash/graph differs, Cargo wants further lock edits, or unrelated probe compile failure remains | HARD STOP lock/build gate | Retain exact error and expected/actual diff; continue independent tests | Unlocked regeneration, different version, source workaround | I8; reviewer |
| D18 | Required tool/runtime/registry/network unavailable after ordinary setup | DEFER AND CONTINUE | Archive attempts; mark affected gate BLOCKED; run independent checks | Substitute CI/fake service or declare unexecuted gate passed | Environment classification; reviewer if essential dependency persists |
| D19 | RustFS port occupied by an unowned process or image/health checks fail | DEFER AND CONTINUE | Preserve diagnostics, leave foreign service intact, complete local work | Kill unowned process, change image/port or skip ignored bodies silently | Real-boundary gate; reviewer |
| D20 | Test/QA failure asserted pre-existing or flaky | DEFER AND CONTINUE classification | Reproduce same command on exact relevant baseline for pre-existing; preserve distinct executions for nondeterminism | Call it unrelated/flaky based on guess or rerun success | Failure taxonomy and affected mandatory gate; reviewer |
| D21 | One of prescribed correctness tests exposes production defect or scope requires another non-docs path | HARD STOP affected fix | Report exact file/symbol, failing invariant and smallest design decision | Production change, new hook/API/dependency, tests weakened | I1–I8/source gate; reviewer |
| D22 | Formatting or mechanical helper change would alter R01/pre-D tests | HARD STOP that edit | Preserve frozen region; isolate D helper edits | New rustfmt exception, edit frozen witness or old expectation | R01/compatibility; reviewer |
| D23 | Coverage header/parser schema changes or total cannot be reconciled | HARD STOP interpretation | Keep raw output; run independent checks | Guess columns, claim branches measured, lower85% | Coverage/evidence; reviewer |
| D24 | Nonfatal unchanged adapter warning under exact QA16 | AUTO-RESOLVE | Record warning and command's actual6-pass/exit0 result | Out-of-scope cleanup or calling this warnings-denied lint evidence | QA16 report; executor |
| D25 | Accepted source changes after FIX_TESTED | AUTO-RESOLVE | Retain superseded receipts, new freeze, prescribed final reruns | Reuse previous source's acceptance as current | All final local gates; executor |
| D26A | Hosted results remain running/inaccessible after20×30s bound, with no completed required failure | DEFER AND CONTINUE | Complete local/documentation/delivery; report CI_PENDING/unverified named line precisely | Old-head substitution, indefinite polling or green-job/body inference | Hosted gate; reviewer/service |
| D26B | Required current-head hosted job finishes failed/cancelled/timed-out/action-required or unexpectedly skipped | DEFER AND CONTINUE diagnosis | Preserve exact conclusion/logs and report CI_FAILED; mechanical authorized test fixes use D05/D25, production/scope defect uses D21 | Label failure pending/pass, rerun merely to obtain green, weaken workflow or invent a fix | Hosted failure class and dependent closure; reviewer |
| D26C | GitHub push/body update/head verification unavailable after complete local work | DEFER AND CONTINUE | Retain local commits, prepared PR body and evidence; report NOT_DELIVERED unless remote head equality and required update are verified | Claim delivery, invent remote status or switch repository/account | Exact attempted operation/error and local source identities; reviewer/environment owner |
| D27 | Disk≥60%, cleanup would affect foreign assets | DEFER AND CONTINUE | Preserve ownership, record blocker, perform only safe authorized cleanup | Broad destructive reset/delete of foreign state | Cleanup receipt; reviewer |
| D28 | Any unlisted condition requires semantic/architectural choice or unsafe assumption | HARD STOP affected work | Record exact facts/options/smallest required amendment; continue only provably independent work | Invent policy, expand scope, weaken oracle or claim closure | Affected invariant/gate; reviewer |

Every decision-register entry records ID, trigger/source evidence, chosen category, action, prohibited alternatives avoided, affected tasks/gates and remaining owner. Successful steps and AUTO-RESOLVE outcomes never require renewed permission.

## 13. Acceptance, artifacts, reviewer checklist, and handoff

### 13.1 Required F1 artifact layout

```text
docs/pr-artifacts/perf-07-d-f1/
  PERF07D_F1_DETAILED_FIX_PLAN.md
  PERF07D_F1_EXECUTION_REPORT.md
  evidence/
    correctness-worksheet.md
    historical-corrections.md
    decision-register.md
    measured-values.md
    source-identities.tsv
    source-freeze.tsv
    lock-graph.json
    canonical-selected-probe-lock.patch.b64
    commands/                 # final/base JSON + raw or lossless .raw.b64
    recovered-original/       # only genuinely recovered original bytes
    red-replay/               # only if replay was required; labelled as replay
    superseded/               # retained failed/superseded F1 freezes
    ci/                       # original-head reviewed CI only; new-head CI pending here
    scripts/                  # byte-identical record_command + coverage parser
    encoding.json             # only if encoded raw files are used
    manifest.json
```

Do not fabricate empty recovered-original evidence or a history that does not exist. The terminal receipt and new-H_FIX CI logs remain post-head task evidence because they describe H_FIX after that commit exists. Provide the exact accessible package location, separate post-head manifest and receipt hash in final delivery/PR body. Do not make a further docs commit solely to embed these results. The committed F1 report honestly records hosted status as pending-at-closeout and points to this later package.

### 13.2 Separate implementation and correctness acceptance

**Implementation gate:** allowed test changes compile; exact one-file lock repair applied; no production/source-scope drift; no new bodies; R01/pre-D witnesses unchanged; all required local QA and standalone build gates pass on actual `FIX_TESTED`.

**Correctness gate:** each I1–I9 has complete positive/negative boundary assertions, exact planned row execution/observations, independent literals, real FsDirectory/RustFS topology, cancellation/resource recovery, sibling/batch/PIT coverage and truthful evidence. A green incomplete body does not close a missing row.

**Evidence/delivery gate:** provenance/source-freeze/manifest validate; missing history disclosed; final current-head CI classified; normal push/PR equality verified; terminal receipt and cleanup recorded. Report local acceptance separately if hosted proof remains pending. Roadmap status follows these gates.

### 13.3 Reviewer checklist

- [ ] Production Rust and all inherited B/C/D-R01 contracts unchanged; no hidden observer or API edit.
- [ ] S01 uses real df3 bytes/two real live slots; ordinary admission and exact later postings error proven.
- [ ] X01 verifies late corruption before callback,9/384 cap,14/16/19 work, zero ledger balances and actual move proof.
- [ ] Q02 actually executes24 searches with B/C forcing and actual sticky B1/B3 refusal/recovery controls.
- [ ] Q01/Q03/Q04/Q05/Q08 check complete results and correct per-attempt work, with cancellation callback exceptions scoped correctly.
- [ ] Q06 executes38 actual attempts with cap precedence, separate ordinary probes, no incomplete certificate, and warm phrase positional work.
- [ ] Q07 executes25 query/selection attempts, real normless unrelated corruption and unchanged sibling contracts.
- [ ] B01 verifies exact f32 scores/projections/formulas/invalid-slot release; B02 includes the actual old-token/new-PIT failure within11calls.
- [ ] Real-boundary47/39 successes and73/27 per-hit counts now follow complete assertions; all tokens checked; stale rejection counted separately.
- [ ] Only canonical selected-probe lock graph changes; locked stable and MSRV builds actually pass.
- [ ] QA01–QA18 plus probe-msrv and both coverage modes pass on the recorded final freeze; actual Lines columns retained.
- [ ] Old evidence stays byte-identical; corrections distinguish original execution, replay, missing history, current results and CI status.
- [ ] Final non-docs blobs equal between FIX_TESTED and H_FIX; PR remains draft/open/unmerged.

### 13.4 Suggested replacement PR description

Use actual completed results to fill the bracketed evidence fields; never publish placeholders as claims.

> PERF-07-D adds explicit Legacy, NoScores and CountOnly query demand while retaining existing storage, validation and batch contracts. Independent review found that several acceptance tests did not exercise all required cases, and that the standalone selected-probe lock predated the current stored-lz4 default.
>
> F1 completes the prescribed adversarial/output/resource/cursor/batch and real-boundary assertions inside the existing test inventory, preserves production code and the frozen RED witness, and normalizes only the selected-probe lock to the existing workspace lz4 pins. The new evidence package corrects historical coverage/provenance claims and distinguishes recovered original logs from any immutable-RED replay.
>
> Validation: FIX_TESTED [full SHA/tree]; local gates [actual status and counts]; real FsDirectory/RustFS [actual named body totals]; workspace Lines [actual two values]; QA18 and MSRV probe [actual results]; H_FIX [full SHA/tree], with docs-only successor proof; current-head hosted run [actual run/job/checkouts/status]. Historical corrections and measured case matrix: [F1 artifact links].
>
> Draft, unmerged; independent review pending. No timing/speedup claim. Production architectural changes and the remote standalone compact→mutation-free commit issue remain outside this follow-up.

### 13.5 Residual limits and critical coding-agent instructions

This plan closes the observed acceptance/evidence/build gaps; it does not establish a performance speedup or exhaustively prove every query. PERF-07-I owns timing. PERF-07-E through H retain their existing future scope; do not absorb format, bounded-block, pruning or other optimizations. The separately deferred remote lifecycle issue remains separate. The CountOnly empty projection-helper call is a disclosed no-op detail, not a required production edit.

The historical original RED/superseded execution bytes may remain unavailable even after a faithful archived-source replay; state that limit. New complete executed evidence must stand on its own. Covered production failure/cancellation/resource invariants cannot be waived by that historical distinction.

Execute continuously. Reuse the specified architecture and finite fixtures. Observe before recovering. Count actual attempts by category. Preserve exact expected values and source identities. Stop affected work for an unlisted design choice or newly exposed production bug; report the smallest decision needed, then continue independent authorized work. Deliver the reviewed existing draft with a precise acceptance status, not an unsupported “all done.”

## Appendix A. Exact canonical selected-probe lock patch

The exact diff is encoded losslessly to preserve its context-blank bytes while allowing the plan itself to pass `git diff --check`. Decode the single Base64 block between the exact markers using the following script; the result is the original statically audited patch, SHA-256 `0fb1a71739f7eca6021611b4c4973fdf9dbf1b5c8017b3d89ecad4583c48b1e7`. Do not trim or regenerate the diff. Commit only its `.patch.b64` representation with decoded byte-count/hash metadata; keep the decoded `.patch` in ignored task evidence. The coding agent must still execute both locked builds.

```sh
python3 - "$PERF07DF1_ARTIFACT/PERF07D_F1_DETAILED_FIX_PLAN.md" \
  "$PERF07DF1_EVIDENCE/canonical-selected-probe-lock.patch" <<'PY_DECODE'
from pathlib import Path
import base64, hashlib, re, sys
plan, output = map(Path, sys.argv[1:])
pattern = (r"^<!-- PERF07DF1_LOCK_PATCH_BEGIN -->\n```base64\n"
           r"(.*?)^```\n<!-- PERF07DF1_LOCK_PATCH_END -->$")
blocks = re.findall(pattern, plan.read_text(), re.MULTILINE | re.DOTALL)
assert len(blocks) == 1, "exactly one canonical patch block"
raw = base64.b64decode(blocks[0])
expected = "0fb1a71739f7eca6021611b4c4973fdf9dbf1b5c8017b3d89ecad4583c48b1e7"
assert hashlib.sha256(raw).hexdigest() == expected
with output.open("xb") as handle:
    handle.write(raw)
print(f"canonical patch: {len(raw)} bytes; sha256={expected}")
PY_DECODE
```

<!-- PERF07DF1_LOCK_PATCH_BEGIN -->
```base64
LS0tIGEvYmVuY2htYXJrcy9wcjE1aV9iL3NlbGVjdGVkX3Byb2JlL0NhcmdvLmxvY2sKKysrIGIv
YmVuY2htYXJrcy9wcjE1aV9iL3NlbGVjdGVkX3Byb2JlL0NhcmdvLmxvY2sKQEAgLTEyLDE4ICsx
Miw2IEBACiBdCiAKIFtbcGFja2FnZV1dCi1uYW1lID0gImNjIgotdmVyc2lvbiA9ICIxLjEwLjAi
Ci1zb3VyY2UgPSAicmVnaXN0cnkraHR0cHM6Ly9naXRodWIuY29tL3J1c3QtbGFuZy9jcmF0ZXMu
aW8taW5kZXgiCi1jaGVja3N1bSA9ICI4NmUwNTVmYTZlM2U0MGFkNjE4N2JhMjViNjg1NWVlYjYz
NWQ1MjcxZjhlMGYwZTFlOWE1ODI2YjhkNzViZWEwIgotZGVwZW5kZW5jaWVzID0gWwotICJmaW5k
LW1zdmMtdG9vbHMiLAotICJqb2JzZXJ2ZXIiLAotICJsaWJjIiwKLSAic2hsZXgiLAotXQotCi1b
W3BhY2thZ2VdXQogbmFtZSA9ICJjZmctaWYiCiB2ZXJzaW9uID0gIjEuMC41Igogc291cmNlID0g
InJlZ2lzdHJ5K2h0dHBzOi8vZ2l0aHViLmNvbS9ydXN0LWxhbmcvY3JhdGVzLmlvLWluZGV4IgpA
QCAtNzQsMTIgKzYyLDYgQEAKICAicXVvdGUiLAogICJzeW4iLAogXQotCi1bW3BhY2thZ2VdXQot
bmFtZSA9ICJmaW5kLW1zdmMtdG9vbHMiCi12ZXJzaW9uID0gIjAuMS4xNSIKLXNvdXJjZSA9ICJy
ZWdpc3RyeStodHRwczovL2dpdGh1Yi5jb20vcnVzdC1sYW5nL2NyYXRlcy5pby1pbmRleCIKLWNo
ZWNrc3VtID0gIjFjNjY5MTVjYzUzOTEwOTdkZTdhMmIwYjk3MmU4NTA1YWEzM2MwZGY0MDFmZDNh
NjgxMWRiZGIzMjg4MWJhNDgiCiAKIFtbcGFja2FnZV1dCiBuYW1lID0gImZzdCIKQEAgLTE3MCwx
NyArMTUyLDYgQEAKIF0KIAogW1twYWNrYWdlXV0KLW5hbWUgPSAiZ2V0cmFuZG9tIgotdmVyc2lv
biA9ICIwLjQuMyIKLXNvdXJjZSA9ICJyZWdpc3RyeStodHRwczovL2dpdGh1Yi5jb20vcnVzdC1s
YW5nL2NyYXRlcy5pby1pbmRleCIKLWNoZWNrc3VtID0gIjMwMGU4ODNkNzU2YjJlNGVjOTRlMDI3
OTFmMzliMDRiNTIyMjc2MTM4ODUyY2ZjNDFkOWZiN2U5MDQxMDYwOTkiCi1kZXBlbmRlbmNpZXMg
PSBbCi0gImNmZy1pZiIsCi0gImxpYmMiLAotICJyLWVmaSIsCi1dCi0KLVtbcGFja2FnZV1dCiBu
YW1lID0gImh5YnJpZC1hcnJheSIKIHZlcnNpb24gPSAiMC40LjE1Igogc291cmNlID0gInJlZ2lz
dHJ5K2h0dHBzOi8vZ2l0aHViLmNvbS9ydXN0LWxhbmcvY3JhdGVzLmlvLWluZGV4IgpAQCAtMzI3
LDE2ICsyOTgsNiBAQAogY2hlY2tzdW0gPSAiOGY0MmE2MGNiZGY5YTk3ZjVkMjMwNWYwOGE4N2Rj
NGUwOTMwOGQxMjc2ZDI4Yzg2OWM2ODRkNzc3NzY4NTY4MiIKIAogW1twYWNrYWdlXV0KLW5hbWUg
PSAiam9ic2VydmVyIgotdmVyc2lvbiA9ICIwLjEuMzUiCi1zb3VyY2UgPSAicmVnaXN0cnkraHR0
cHM6Ly9naXRodWIuY29tL3J1c3QtbGFuZy9jcmF0ZXMuaW8taW5kZXgiCi1jaGVja3N1bSA9ICIx
YzAwYWNiZDI5ZWFiYWQ0YTIzOTJmYTBlOTIxYzg3NDkzNGRiYmY0MTk0MzEyYWQyMGYwNGEwZWQ2
N2EzY2IzIgotZGVwZW5kZW5jaWVzID0gWwotICJnZXRyYW5kb20iLAotICJsaWJjIiwKLV0KLQot
W1twYWNrYWdlXV0KIG5hbWUgPSAibGliYyIKIHZlcnNpb24gPSAiMC4yLjE5MSIKIHNvdXJjZSA9
ICJyZWdpc3RyeStodHRwczovL2dpdGh1Yi5jb20vcnVzdC1sYW5nL2NyYXRlcy5pby1pbmRleCIK
QEAgLTM0OSw2ICszMTAsMTUgQEAKIGNoZWNrc3VtID0gIjQ3ZDlkMTlkMWQ2ZWZhMDEwOWQyZjY1
ZmY0Yzg1Y2RkZDUwYmQ1NzJlNWEwMDEyN2FiMTA5ODcyOTBiY2VmYWUiCiAKIFtbcGFja2FnZV1d
CituYW1lID0gImx6NF9mbGV4IgordmVyc2lvbiA9ICIwLjExLjYiCitzb3VyY2UgPSAicmVnaXN0
cnkraHR0cHM6Ly9naXRodWIuY29tL3J1c3QtbGFuZy9jcmF0ZXMuaW8taW5kZXgiCitjaGVja3N1
bSA9ICIzNzNmNWVjZWVlYWI3OTI1ZTBjMTA5ODIxMmYyZmJjNGQ0MTZhZGVjOWQzNTA1MWE2YWIy
NTFlODI0YzE4NTRhIgorZGVwZW5kZW5jaWVzID0gWworICJ0d294LWhhc2giLAorXQorCitbW3Bh
Y2thZ2VdXQogbmFtZSA9ICJtZW1jaHIiCiB2ZXJzaW9uID0gIjIuOC4zIgogc291cmNlID0gInJl
Z2lzdHJ5K2h0dHBzOi8vZ2l0aHViLmNvbS9ydXN0LWxhbmcvY3JhdGVzLmlvLWluZGV4IgpAQCAt
MzU5LDEyICszMjksNiBAQAogdmVyc2lvbiA9ICIwLjIuMTciCiBzb3VyY2UgPSAicmVnaXN0cnkr
aHR0cHM6Ly9naXRodWIuY29tL3J1c3QtbGFuZy9jcmF0ZXMuaW8taW5kZXgiCiBjaGVja3N1bSA9
ICJhODkzMjJkZjllYmUxYzE1NzhkNjg5YzkyMzE4ZTA3MDk2N2QxMDQyYjUxMmFmYmU0OTUxODcy
M2Y0ZTZkNWNkIgotCi1bW3BhY2thZ2VdXQotbmFtZSA9ICJwa2ctY29uZmlnIgotdmVyc2lvbiA9
ICIwLjMuMzQiCi1zb3VyY2UgPSAicmVnaXN0cnkraHR0cHM6Ly9naXRodWIuY29tL3J1c3QtbGFu
Zy9jcmF0ZXMuaW8taW5kZXgiCi1jaGVja3N1bSA9ICJmNmI0NjRmYmM3NGUxNDlhMzkyNDM2YjE3
ZDUyM2Y3NjllMDU3Y2I2ODc3ZjZhNWM0NjE4YmM2ZjExODAwNTQ4IgogCiBbW3BhY2thZ2VdXQog
bmFtZSA9ICJwb3RlbnRpYWxfdXRmIgpAQCAtNDE5LDYgKzM4Myw3IEBACiAgImZ1dHVyZXMtdGlt
ZXIiLAogICJpY3VfY2FzZW1hcCIsCiAgImlkbmEiLAorICJsejRfZmxleCIsCiAgInB1YmxpY3N1
ZmZpeCIsCiAgInF1ZXJ2YW50LW9iamVjdHN0b3JlIiwKICAicmVnZXgtc3ludGF4IiwKQEAgLTQy
OCw3ICszOTMsNiBAQAogICJ1bmljb2RlLW5vcm1hbGl6YXRpb24iLAogICJ1bmljb2RlLXNlY3Vy
aXR5IiwKICAidW5pY29kZS1zZWdtZW50YXRpb24iLAotICJ6c3RkIiwKIF0KIAogW1twYWNrYWdl
XV0KQEAgLTQ0NiwxMiArNDEwLDYgQEAKIGRlcGVuZGVuY2llcyA9IFsKICAicHJvYy1tYWNybzIi
LAogXQotCi1bW3BhY2thZ2VdXQotbmFtZSA9ICJyLWVmaSIKLXZlcnNpb24gPSAiNi4wLjAiCi1z
b3VyY2UgPSAicmVnaXN0cnkraHR0cHM6Ly9naXRodWIuY29tL3J1c3QtbGFuZy9jcmF0ZXMuaW8t
aW5kZXgiCi1jaGVja3N1bSA9ICJmOGRjYzljN2Q1MmE4MTE2OTdkMjE1MWM3MDFlMGQwODk1NmY5
MmIwZTI0MTM2Y2Y0Y2YyN2I1N2E2YTBkOWJmIgogCiBbW3BhY2thZ2VdXQogbmFtZSA9ICJyZWdl
eC1zeW50YXgiCkBAIC01MzYsMTIgKzQ5NCw2IEBACiBdCiAKIFtbcGFja2FnZV1dCi1uYW1lID0g
InNobGV4IgotdmVyc2lvbiA9ICIyLjAuMSIKLXNvdXJjZSA9ICJyZWdpc3RyeStodHRwczovL2dp
dGh1Yi5jb20vcnVzdC1sYW5nL2NyYXRlcy5pby1pbmRleCIKLWNoZWNrc3VtID0gImY4ZmFkZDU5
Yzg1NWVmMjA4MGRlY2RlZjhmZjE2MWViNjY2MWI4NjkzM2M5ZDgyZTViYTI5ZGM2MDJhNTVhYmEi
Ci0KLVtbcGFja2FnZV1dCiBuYW1lID0gInNsYWIiCiB2ZXJzaW9uID0gIjAuNC4xMiIKIHNvdXJj
ZSA9ICJyZWdpc3RyeStodHRwczovL2dpdGh1Yi5jb20vcnVzdC1sYW5nL2NyYXRlcy5pby1pbmRl
eCIKQEAgLTU5Nyw2ICs1NDksMTIgQEAKIHZlcnNpb24gPSAiMS4xMy4zIgogc291cmNlID0gInJl
Z2lzdHJ5K2h0dHBzOi8vZ2l0aHViLmNvbS9ydXN0LWxhbmcvY3JhdGVzLmlvLWluZGV4IgogY2hl
Y2tzdW0gPSAiZmQzY2EzMTRmNjkyZWZkNmM4NjhmODQwOGY1M2ZlNDQ0NjM0YTg0NWY5NmMwMjhi
OTdkMzVmNmExZjc5ZjBlZSIKKworW1twYWNrYWdlXV0KK25hbWUgPSAidHdveC1oYXNoIgordmVy
c2lvbiA9ICIyLjEuNSIKK3NvdXJjZSA9ICJyZWdpc3RyeStodHRwczovL2dpdGh1Yi5jb20vcnVz
dC1sYW5nL2NyYXRlcy5pby1pbmRleCIKK2NoZWNrc3VtID0gIjg2YTgwMWIzY2VhMzQyYTA2ZDQ2
OGM4NzEwNjYyYWEyOWU1ZTA1ZTRmNWMwZDYyZjAwYmJiN2YyYWQ3OTQxYzIiCiAKIFtbcGFja2Fn
ZV1dCiBuYW1lID0gInR5cGVudW0iCkBAIC03NDAsMzEgKzY5OCwzIEBACiAgInF1b3RlIiwKICAi
c3luIiwKIF0KLQotW1twYWNrYWdlXV0KLW5hbWUgPSAienN0ZCIKLXZlcnNpb24gPSAiMC4xMy4z
Igotc291cmNlID0gInJlZ2lzdHJ5K2h0dHBzOi8vZ2l0aHViLmNvbS9ydXN0LWxhbmcvY3JhdGVz
LmlvLWluZGV4IgotY2hlY2tzdW0gPSAiZTkxZWUzMTFhNTY5YzMyNzE3MTY1MTU2NmUwNzk3MjIw
MGU3NmZjZmUyMjQyYTRmYTQ0NjE0OWEzODgxYzA4YSIKLWRlcGVuZGVuY2llcyA9IFsKLSAienN0
ZC1zYWZlIiwKLV0KLQotW1twYWNrYWdlXV0KLW5hbWUgPSAienN0ZC1zYWZlIgotdmVyc2lvbiA9
ICI3LjMuMCIKLXNvdXJjZSA9ICJyZWdpc3RyeStodHRwczovL2dpdGh1Yi5jb20vcnVzdC1sYW5n
L2NyYXRlcy5pby1pbmRleCIKLWNoZWNrc3VtID0gIjY0ZDgwNjQ5YWI2ZGI5ZDlmNmY5YzgwYTQw
YmVjZDk0OGVkYTQ3MTRhMGE1YWM4YzRkMTU3YTMyMjMxYzc4ODIiCi1kZXBlbmRlbmNpZXMgPSBb
Ci0gInpzdGQtc3lzIiwKLV0KLQotW1twYWNrYWdlXV0KLW5hbWUgPSAienN0ZC1zeXMiCi12ZXJz
aW9uID0gIjIuMS4yK3pzdGQuMS41LjciCi1zb3VyY2UgPSAicmVnaXN0cnkraHR0cHM6Ly9naXRo
dWIuY29tL3J1c3QtbGFuZy9jcmF0ZXMuaW8taW5kZXgiCi1jaGVja3N1bSA9ICI0ODFhZGE5YzU0
M2IyMzIzY2JiN2JiZGJiNTI0OTE3N2ZiZjAxODhlZDk1OWVkMmMxNWU0YjIyNDIxYzg0ZWQzIgot
ZGVwZW5kZW5jaWVzID0gWwotICJjYyIsCi0gInBrZy1jb25maWciLAotXQo=
```
<!-- PERF07DF1_LOCK_PATCH_END -->

## Appendix B. Immutable review references

All source links below are pinned to reviewed FIX_BASE, so later branch movement does not silently change the review basis.

- [Original D plan](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/docs/pr-artifacts/perf-07-d/PERF07D_DETAILED_IMPLEMENTATION_PLAN.md) and [authoring guide](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
- [Score S01 and demand observations](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/crates/quervant-core/src/search/score.rs), [private evaluator X01](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/crates/quervant-core/src/search/execute.rs), and [Unified Q01–Q08](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/crates/quervant-core/src/search/unified.rs).
- [Batch B01/B02](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/crates/quervant-core/src/search/batch.rs), [real filesystem I01](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/crates/quervant-core/tests/perf06_c2_physical.rs), and [real RustFS RF01](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/crates/quervant-core/tests/pr15g_b_rustfs.rs).
- [Selected-probe lock](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/benchmarks/pr15i_b/selected_probe/Cargo.lock) and [current core manifest](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/crates/quervant-core/Cargo.toml).
- [Original execution report](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/docs/pr-artifacts/perf-07-d/PERF07D_EXECUTION_REPORT.md), [evidence manifest](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/docs/pr-artifacts/perf-07-d/evidence/manifest.json), and [actual final command identity](https://github.com/yduchesne/quervant/blob/ce9221e8485c06f3c68b2ccbe66ef7f2878ced79/docs/pr-artifacts/perf-07-d/evidence/commands/qa11-f4.json).
- [Current reviewed-head Rust CI](https://github.com/yduchesne/quervant/actions/runs/46350864949) and [named RF01 job](https://github.com/yduchesne/quervant/actions/runs/46350864949/job/141623828711).
