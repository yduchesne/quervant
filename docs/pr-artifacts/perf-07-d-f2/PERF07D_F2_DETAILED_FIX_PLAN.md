# PERF-07-D-F2 — Finish the remaining acceptance proofs on PR #138

**Document type:** detailed execution contract for a low-reasoning coding agent.  
**Review date:** 2026-11-30, America/Los_Angeles.  
**Target:** existing `dev/perf-07-d`, draft PR [#138](https://github.com/yduchesne/quervant/pull/138).  
**Disposition at the reviewed head:** changes required; F1 repaired several real findings but did not complete acceptance.  
**Dominant objective:** complete the finite, already designed demand/output/work/resource/cursor proofs, repair misleading test setup and accounting, and produce truthful evidence without changing production behavior.

This is a continuation of the reviewed partial F1 implementation. It does not restart PERF-07-D. Preserve the verified F1 dictionary-boundary repair, canonical selected-probe lock, successful literal assertions, recovered original RED evidence, and the unchanged production implementation. The executable remainder is fully specified below; the agent must not choose a new design.

## 0. Execution authority, baseline and status

### 0.1 Continuous execution authorization

Execute the approved plan from its authorized starting point through **all remaining prescribed work** without asking for routine reconfirmation. Continue automatically after successful preflight, stage completion, permitted AUTO-RESOLVE decisions, and ordinary verification checkpoints. Stop affected work only for an applicable HARD STOP, a genuinely missing human decision, or an essential unavailable external dependency. If an obstacle is isolated, record its scope and continue every independent, safe, authorized task. A progress report or a successful checkpoint is not a request for approval.

The previous report's phrase “not fully added within the allowed test-only session” does not identify an external dependency or an architectural decision. The omitted B1, sibling/normless, two-field and pointer/cap rows are expressly authorized here. Complete them. Do not stop merely because a body compiles, because QA passes with incomplete assertions, because a phase ended, or to ask whether to perform the next listed row.

This plan authorizes scoped test/artifact edits and ordinary delivery to the existing branch when the user authorizes its execution. It does not authorize merging, marking ready, force-pushing, altering CI policy, production redesign, or unrelated messages/comments. Preserve draft/open/unmerged state.

### 0.2 Immutable identities

Use complete SHAs in receipts. Short forms are prose conveniences only.

| Name | Commit | Tree / meaning |
|---|---|---|
| `BASE_D` / inspected fresh main | `7918c9cffa46ad3d753f913ccd9d97daf6b3750a` | `ac373d52af6b2794aca0509e25c41ccbf355c845`; merged PERF-07-C/F1 |
| Original D final / F1 base | `ce9221e8485c06f3c68b2ccbe66ef7f2878ced79` | `87555466b2213ec97db19e8e188531aa5b9f1401` |
| Original D RED | `742b8905ce96de4c2b8362ede3a1fc94e0d5bb62` | preserved historical witness; no new RED mutation |
| Original D declared freeze | `5f86bcc27f7705b5ef48d309a2b1e92899c6989a` | declared source; distinguish actual final-command source below |
| Original D actual final-command source | `5e12971c31274518300c1dc116ddc8e4111fcd7b` | `c396523eaf8df7d95af9e477a33dbbb7c34ce5c9`; non-docs equivalent to declared freeze; preserved historical correction |
| F1 tested | `929e20d2b817d63cd1c61014546518c8ee6501e8` | `22abb68ff314a4bab8218909d58a47255df8ef65` |
| **`F2_BASE`** = reviewed F1 head | **`3a94d6abef12e1e1976d7b22521cf9cd39dd538b`** | **`11250ce3c43b944273d36441cf16476b7d7e95be`** |
| `F2_TESTED` | created by executor after all allowed source edits | clean immutable commit; all final local gates run here |
| `H_F2` | final docs/evidence-only descendant of `F2_TESTED` | remote branch and PR head must equal it |

At review, F1 tested→F1 head has no non-docs change. Original D final→F1 head changes exactly six non-docs paths: four Rust test-bearing source files (`score`, `execute`, `unified`, `batch`), the physical integration test, and the selected-probe lock. RF01's file did **not** change in F1. F2's allowlist differs: five Rust test-bearing paths, no lock or score edits.

The original F1 contract is preserved at `docs/pr-artifacts/perf-07-d-f1/PERF07D_F1_DETAILED_FIX_PLAN.md`, SHA-256 `509d151273e5fa19448da18dfbcdb6e3dba81b83e8ee073a74dbf7d2955fccc3`. This F2 contract contains the remaining design and its explicit corrections. Do not edit that historical document. This document supersedes only the remaining steps and corrected oracles expressly described here.

### 0.3 Terminal states

Keep implementation, correctness, evidence, hosted status and delivery separate.

| State | Exact condition |
|---|---|
| `PERF07_D_F2_BLOCKED` | Any prescribed local row/assertion/topology/QA/provenance gate is incomplete or failed, or an unresolved required decision remains |
| `PERF07_D_F2_LOCAL_ACCEPTANCE_PASS_CI_PENDING` | Every local implementation/correctness/evidence gate passed at the actual final source, but required current-head hosted evidence remains pending/inaccessible within the observation bound |
| `PERF07_D_F2_LOCAL_ACCEPTANCE_PASS_CI_FAILED` | Local acceptance passed but a required current-head hosted check failed/cancelled/timed out/action-required or was unexpectedly skipped |
| `PERF07_D_F2_ACCEPTANCE_PASS` | Local gates and required current-head hosted evidence passed; independent review still required |
| `DELIVERY_STATUS=DELIVERED` | Normal push succeeded, remote and PR head equal `H_F2`, required PR body update verified; this does not imply acceptance |
| `DELIVERY_STATUS=NOT_DELIVERED` | Those delivery conditions have not been verified |

No `[DONE]`/ready/accepted claim follows from a green subset or from delivery alone. A genuinely blocked partial result must identify exact missing rows and the rule that prevents progress. It must not describe unimplemented authorized rows as completed.

## 1. Review findings and reconciliation of existing work

### 1.1 Verified repairs to preserve

The review inspected the pushed source, committed raw evidence and GitHub Actions. Cargo is unavailable in the review environment; these are source/evidence checks, not newly executed local Rust tests.

| Capability / evidence | Classification | F2 treatment |
|---|---|---|
| Production demand implementation and existing ownership/storage contracts | Implemented; no production change in F1; no new production defect identified by this review | Freeze production; retain full regressions; a newly exposed production defect stops its dependent fix |
| S01 actual `hello` dictionary df2→3, ordinary admission, real live count2, cardinality `Ok(None)`, exact later postings-open error, valid df2 control | DONE + VERIFIED by source and executed F1 body | Freeze all of `score.rs`; rerun existing body through D suite |
| X01 real final doc7 frequency0, exact ZeroFrequency7, no callback, work14, zero ledger balances | DONE + VERIFIED for that subrow | Preserve bytes/error oracle; isolate its locals and complete remaining proof |
| Q01 request count100; Q03 currently exercised page-end literal tuples; Q04 CountOnly aggregate zero-score checks; Q08 empty NoScores mode | DONE + VERIFIED for those specific assertions | Preserve them; add the missing surrounding work/output proof |
| Q02 B/C/B3 controls and real delete masks | PARTIAL | Preserve working setup/assertions; add B1 and per-request full observations/results; correct only the documented C-plan oracle |
| B01 Legacy slot0 f32 bits/projected values; B02 real stale-PIT error; I01 added fields/tuples | PARTIAL | Preserve these checks; complete the remaining slots, schedule and identity assertions |
| Canonical selected-probe lock; stable/MSRV `--locked` checks | DONE + VERIFIED | Freeze lock/manifests; rerun locked checks as regression gates |
| Recovered original RED receipt and immutable R01 | DONE + VERIFIED | Reuse history; do not replay/rewrite RED for this test-only continuation |
| F1 artifact integrity | DONE + VERIFIED | 121 listed artifacts and 53 encoded entries verify; 52 command receipt/raw pairs match; preserve historical bytes |
| F1 final source receipts/freeze | DONE + VERIFIED | 30 final receipts attest clean `929e20d2…`, exit0; docs-only successor verified; retain as F1 baseline, not F2 final evidence |
| Q05 two-field/resource/cancellation proof; Q07 real normless/sibling rows; Q02 B1; X01 cap/pointer row | NOT STARTED/PARTIAL as specified below | Implement exact prescribed remainder continuously |
| RF01 F1 oracle repair | NOT STARTED | Its file is byte-identical to pre-F1; complete D-only assertions |

### 1.2 Required findings

| ID | Priority | Observed defect | Required result |
|---|---|---|---|
| F2-01 | P1 acceptance blocker | Q06 cap calls use the pristine native fixture after earlier successful certification, not the corrupted-position snapshot; `_counts` is discarded. Therefore the passing cap test does not prove precedence over the real late fault. | Fresh corrupt-P query owner per mode, exact cap5/requested6 and 30 positional varints; capture incomplete-cursor and callback observations before recovery |
| F2-02 | P2 | X01 late-corruption `let live`/`summary` shadows the three-live setup through the rest of the function. Final scored/generic rows now see eight live IDs while prepared stats came from three. Equality-only checks hide this change. Exact9/384 cap, move-pointer and per-row cleanup proofs remain absent. | Scope late-corrupt locals; restore exact IDs0/1/2, work19, cap9/384, full zero-scoring/ledger and move evidence |
| F2-03 | P1 acceptance blocker | Required unit/batch proof remains incomplete beyond the four admitted gaps: Q01 lacks work-elision and repeat equality; Q03 accepts arbitrary Some Legacy scores; Q05 omits per-attempt zero-work/output/P evidence; Q06 omits separate probes/phrase reads; Q07/B01/B02/Q08 retain specified gaps. | Complete the existing finite bodies using the prescribed literal oracles and observation protocol; no new bodies or production changes |
| F2-04 | P2 | I01 still has adaptive paging, snapshot-derived identity expectations, discarded compaction outcomes and unchecked teardown. RF01's promised Legacy/CountOnly/token fixes were not applied. | Fixed page schedules, literal generation/view, complete response/token/scalar checks and checked lifecycle/cleanup on real FsDirectory/RustFS |
| F2-05 | P2 | Evidence claims exceed source: Q06 executes40 while saying38; B02 executes12 while saying11; Q05 P/B01 F/R are not printed in the executed logs; worksheet overstates Q01/phrase/RF completion; coverage parser lacks a paired recorder receipt; roadmap still shows the old QA18 block. | Correct history append-only; count actual requests; print actual values; record parser provenance; fresh per-row assertion/receipt worksheet and accurate dated status |
| F2-06 | P2, narrow oracle defect | Q03's newly added helper contains two wrong entries not currently reached as page ends: tag MIN for doc6 returns é instead of z; tag MAX for doc1 returns a instead of z. | Correct exactly those two literal table entries; retain the correct exercised page-end assertions and all existing ordering |

These findings concern missing/misleading acceptance proofs and test setup; they do not establish that the production demand implementation returns incorrect results. Green test bodies with missing assertions cannot close their planned acceptance rows.

### 1.3 Explicit correction to the earlier plan: native C mask work

The F1 plan's Q02 forced-C tuple `(12,0,0)` was incorrect for its prescribed **native** `Fixture::new(&[documents(12)])` owner. `visibility::build_masks_from_readers_cancellable` returns `Some(Arc<Vec<bool>>)` for every segment, including an all-true mask. `prepared_effective_live_docs` intersects whenever that mask is present. Therefore forced local work is correctly **`(decode_flags, intersection_flags, summary_scan_flags)=(12,12,0)`**, and warm retained work is `(0,0,0)`.

F2 explicitly ratifies the current forced tuple for this exact fixture. Add setup assertions `live_mask(0).is_some()`, mask length12, and every flag true, before observation reset. Preserve the native owner, full-response equality and warm tuple. Do not strip its mask to make the old expectation pass; do not change C production code. Record this as a plan-author correction, not a production exception and not blanket permission to adjust observed counters.

This correction does **not** apply to Q06's missing30 read assertion. Q06 uses the wrong owner; fix that fixture binding. The earlier decision register grouped two different causes; distinguish them in the F2 correction record.

### 1.4 Current hosted evidence

Run `46484183306` belongs to reviewed head `3a94d6ab…`. At the final review check, **all five required jobs completed successfully**: `rust`, `msrv`, `rustfs`, `python-benchmark-framework` and `benchmark-adapter-contract`. This supersedes the report’s earlier CI_PENDING observation. The outstanding blocker is incomplete acceptance assertions, not a pending hosted job. The completed RustFS log contains `test perf07d_rf01_real_rustfs_demand_cold_and_pit ... ok` and `5 passed; 0 failed; 0 ignored`.

The RustFS checkout log identifies GitHub's merge commit `1382e607adf2df4e2beacb4a739d8b43ba3b4472`, merging this head into `7918c9cf…`; do not label it a direct head checkout. The merge commit’s tree is `11250ce3c43b944273d36441cf16476b7d7e95be`, exactly equal to H_FIX/F2_BASE, and its two parents are the pinned main and reviewed head; Git tree comparison is empty. Refresh these statuses at execution preflight and at F2 delivery. Old-head success is historical regression evidence, never final F2 evidence. CI becoming fully green does not complete the missing assertions.

## 2. Fixed scope, reuse and correctness contract

### 2.1 Exact allowed edit regions

Only these **five non-docs files** may change from `F2_BASE`:

| Path | Allowed region |
|---|---|
| `crates/quervant-core/src/search/execute.rs` | Existing D X01 body and D-local helpers inside its existing test module |
| `crates/quervant-core/src/search/unified.rs` | Existing D Q01–Q08 bodies and D-local assertion/fixture helpers, including the two Q03 literal fixes; R01 and shared/pre-D helpers frozen |
| `crates/quervant-core/src/search/batch.rs` | Existing D B01/B02 bodies and D-only batch assertion helpers |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | Existing D01 helpers and D I01 body only |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | Existing `perf07d_` helpers and D RF01 body only |

New docs live under `docs/pr-artifacts/perf-07-d-f2/`. A single dated F2 subsection may be appended to `docs/PERF_OPTIMIZATION_ROADMAP.md` after final local acceptance, with actual status and historical correction links. Preserve previous subsections. No other existing docs change unless an exact path is approved by a later amendment.

Freeze **all production Rust**, all observer/control definitions and counter semantics, public query/batch contracts, score.rs including S01, all A01–A03/R01/B/C/pre-D tests and shared helpers, all codecs/features/limits/publication/provider behavior, all manifests/locks/workflows and all historical artifact directories. The canonical selected-probe lock must stay byte-identical to `F2_BASE`. Do not create another cache, evaluator, planner, request type, counter framework or dependency. No formatting exception/lint allowance is authorized.

### 2.2 Reuse and ownership

Fresh main already contains the A/B/C prepared metadata/postings/live-owner architecture; D adds demand dispatch on the existing generic/strict/membership paths. Reuse `PreparedLiveDocs`/`LiveDocsView`, `VerifiedSegmentState`, snapshot slots, existing `MetadataMeter`, candidate ledger, actual reader admission, existing request/cursor APIs, test mutation helpers and real integration harnesses. Ownership remains exact snapshot/verified-reader ownership; no state is attached to an external global cache.

Use existing `CopiedSegment`, `c2_f1_snapshot`, `p07a_snapshot`, `Fixture`, `index`, `strict_inputs`, `rebuild_with`, scalar `perf07d_bm25`, input-derived projection helpers, `CancelAfter`, and existing scoped controls unchanged. D-only helper functions may assert outputs or construct the specifically prescribed real fixtures; they may not emulate production search, bypass reader admission, issue hidden extra requests, or alter shared helper semantics.

No transaction, storage format, durability, async boundary or real-service API changes are required. Preserve one logical writer, immutable snapshots, real held PITs, local reopen and remote cold bootstrap/compaction publication topology. Timing/speedup belongs to PERF-07-I. E–H, standalone remote `compact()`→mutation-free `commit()` behavior, distribution and vectors remain out of scope.

### 2.3 Invariant-to-test and cross-component traceability

| Invariant | Falsifiable property / counterexample excluded | Target proof |
|---|---|---|
| I1 Demand work | Every measured NoScores/CountOnly attempt has zero seven-element score activity; CountOnly also omits ordinals/strict evaluator/key/projection work. Compute-then-strip would fail. | X01, all Q requests, isolated private B01 slots and single-slot B02 calls; positive Legacy controls |
| I2 Exact semantics | Membership, ordering, complete projections, scalar bits, aggregation, literal identities and token fields are correct on first/repeated requests. Correct total with stale fields/arbitrary score must fail. | Q01/Q03/Q04/Q05/Q07/Q08/B01/B02/I01/RF01 |
| I3 Actual route/caches | Strict threshold uses effective membership; B/C bypasses and actual B1/B3 refusals exercise intended paths and complete correct results. A fake ForceLegacy replacement for a refusal must fail. | Q02 exact24 schedule, C mask setup, actual fired/retained/fallback observations |
| I4 Decoder/error order | Real late corruption wins before callbacks; cap5 reaches sixth validated posting and wins before doc29; no certificate publishes on incomplete traversal; warm phrase still reads positions. | X01, Q06; preserved S01 regression |
| I5 Limits/cancellation | Exact-at-limit succeeds, one-below has exact error, ledger ends zero, cancellation returns no partial response, same-mode normal/forced P parity holds. | X019/384 and14/16/19; Q05 limits and bounded sweep; B01 retained bytes |
| I6 Sibling compatibility | Lexical/Typed/select_keys/default Legacy retain their own APIs/results/work contracts; real normless unrelated corruption differs only according to demand. | Q07 finite25 schedule; B/C regression |
| I7 Cursor/PIT lifecycle | Demand mismatch rejects before search work; same-demand old token on new PIT gives PIT mismatch; old owners remain stable through real mutation/compaction/cold reopen. | Q03, B02 exact11, I01/RF01 fixed8phases |
| I8 Evidence/source identity | Executed actual rows match assertions/counts and clean immutable source; logs/coverage/history/status are truthful. | Per-body summaries, worksheet, recorder, manifests, source freeze, final CI/receipt |

Public API matrix: Unified demand behavior is verified across generic, strict, membership, aggregation, mutation, resource, cancellation and concurrent-owner paths; public batch propagates demand/score policy and retains its existing budget/PIT ownership; direct Lexical/Typed/select_keys are regression-only siblings. Segment readers/codecs/storage/providers do not change. FsDirectory and RustFS proofs are real production-path integration, not substitutes for isolated library work observations.

### 2.4 States, boundaries and failure matrix

| State/failure | Required outcome / recovery | Tests |
|---|---|---|
| Empty/singleton/absent/all deleted/upsert/held-old | Complete literal empty/nonempty result, correct generation/view; no accidental scoring or CountOnly key/projection | Q04/Q08 |
| M=K+1 / M>K+1; physical df10 but effective4 | Generic at4 and strict at5; masked current generic, old snapshot strict | Q02 |
| Cached / forced-local / sticky-declined | Correct same content, exact work deltas, owner-specific retention/refusal; healthy comparison on fresh owner when sticky | Q02 |
| Corrupt frequency/position/key/column/normless unrelated list | Exact actual typed error at specified boundary; no partial result/incorrect cache publication; prescribed healthy recovery | X01/Q04/Q06/Q07 |
| Exact cap / one-below / partial cancellation | Exact success or existing error payload; zero leaked ledgers; no new partial-result policy | X01/Q05/B01 |
| Same-demand warm repeat / wrong demand token / wrong PIT token | Full repeat equality / exact sort mismatch / exact PIT mismatch; token before reader work where specified | Q01/Q03/B02 |
| Concurrent two workers, same immutable owner | Independent observations; complete equal literal results; parent Legacy still scores | Q08 |
| Real generation transitions/reopen/compaction | Fixed expected identities and old-view retention; explicit checked teardown | I01/RF01 |
| Partial I/O, crashes, retry policies, codec overflow, network outages | No new F2 behavior or fault injection: inherited unchanged subsystem tests run; a newly exposed issue is classified, not repaired outside scope | Full QA / existing real suites |

No benchmark timing threshold, new fuzz framework or synchronization test is needed for these assertion-only edits. Existing finite deterministic counterexamples target each known gap. Residual risk: these tests establish the prescribed cases, not exhaustive semantic proof or performance speedup. No unexecuted required case is accepted as residual risk.

### 2.5 Mandatory pre-edit correctness gate

Before editing, produce `correctness-worksheet.md` with one row per remaining prescribed subcase, not merely per test body. Each row names invariant, precise literal/counter/error, source location, escaping incorrect implementation, required command/topology, and status. Seed it with every remaining step in §§4–6 and the corrected history in §7. Challenge the plan against wrong-owner cap setup, mask shadowing, compute-then-strip, stale projection, arbitrary Some score, incomplete token checks, duplicated calls, unprinted measurements and wrong table entries.

Verify known source preconditions and apply §10's matrix. No dependent implementation may improvise past an unknown outcome. Read fresh main/branch and the authoritative `AGENTS.md`, authoring guide, `ARCHITECTURE.md`, `TESTING.md`, `BENCHMARKING.md`, applicable CI and original D/F1 contracts; this plan supplies the scoped design, not authority to redesign a changed base. Complete safe independent rows continuously.

## 3. Shared assertion and observation protocol

### 3.1 Keep the exact test-body inventory

There remain exactly **16** `perf07d_` library bodies: A01/A02/A03/S01/R01/X01/Q01–Q08/B01/B02. Do not add a seventeenth body to compensate for an incomplete existing one. R01 includes its attribute and must stay byte-identical, SHA-256 `40b91f502c27a9a0f8fbf5b5a775d83b74c4bb2cbc48bfb9bbf9646e19ab5856` for the archived extraction. A01–A03 and the repaired S01 also remain unchanged.

All repaired attempts go inside their existing bodies. Add D-only helpers, not a replacement evaluator or generic test framework. Keep serial and parallel execution viable by using existing scoped/thread-local controls. Print one compact measured-summary line per body requiring actual values, after assertions, with a `PERF07D_F2 <ID>` prefix.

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

### 3.4 Actual counting and summary discipline

Increment the actual attempt counter immediately adjacent to each real search/selection/private slot/batch invocation; include failures in attempts. Count successes, complete checked hits, and checked tokens separately. Never print a planned constant without checking the actual counter. A helper performing no query does not increment attempts. Ordinary reader/probe/certification setup is separately labelled and excluded from search counts. Counter-only summary output comes after all assertions.

Final required category totals:

| Body | Actual target |
|---|---|
| Q01 | 50 first +50 repeat =100 searches |
| Q02 | 10 threshold +4 mask +10 control =24 searches; setup probes separate |
| Q03 | 48 pages +2 rejections +4 JSON/geo =54 attempts;52 successes;108 checked hits;40 tokens |
| Q04 | 9 aggregation +9 edges =18 queries; ordinary key probe separate |
| Q05 | 20 limit calls; cancellation `2P+7` each mode; total `34+2*(P_NS+P_COUNT)` |
| Q06 | 16 corrupt primaries +8 corresponding recoveries +6 competing primaries +6 immediate recoveries +2 phrases =38 searches |
| Q07 | 9 topology +6 injected +3 real-byte +7 sibling/compatibility =25 calls =23 searches +2 selections |
| Q08 | 8 edge +4 worker +1 parent =13 searches |
| B01 | 4 public batches of5 slots +3 separately labelled private slot calls |
| B02 | Exactly11 single-slot pinned batch calls |
| I01 | 47 successes +1 stale failure =48 attempts;73 checked hits;15 tokens |
| RF01 | 39 successes +1 stale failure =40 attempts;27 checked hits;5 tokens;3 provider pairs |

Print actual Q05 P values and B01 F/R/retained values. Print per-control Q02 observations and B1 usage transitions. Do not claim a log retains a measurement merely because a local Rust variable once held it.


## 4. Repair the remaining adversarial and route cases

### 4.1 X01: complete unscored evaluator, allocation and ledger proof

Preserve the already passing late-corruption mutation/error row. First fix its newly introduced local-variable scope: enclose the entire corrupt-row setup/execution/cleanup in a block, or use distinct `corrupt_live`/`corrupt_summary` names. The later scored/generic/shape rows must retain the original three-live mask and summary. Assert the three flags and exact IDs directly; equality between two executions is insufficient.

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

**Late-corruption recipe:** resolve pristine `grp/common` extent and assert df8. Before mutation require payload length63, header `[7,1,8,8,8,8,40]`, document bytes `[7..15]` equal0 then seven1s, frequencies `[15..23]` eight1s, and unchanged positions `[23..63]`. Change only `body[postings_offset+22]` from1 to0 with `rebuild_with(..., SectionKind::Postings, ...)`. Compare the **Postings section body**, requiring exactly one changed byte and unchanged length; rebuilt container descriptors/checksums will necessarily differ too. Capture the positions at `[start+23..start+63]` before mutation and require them byte-identical afterward; all offsets are relative to the grp/common extent start. Ordinary reader admission succeeds. Open a second ordinary `SegmentReader::open` from those rebuilt bytes as an independent owner; its unmetered DocFreq probe returns docs0–6/frequency1 then exact `SegmentError::ZeroFrequency { doc_id: 7 }`. Do not probe on the measured query reader.

Prepare leaves/expansion using pristine data, derive the corrupt reader's all-live summary normally, and invoke actual `visit_strict_term_unscored_with`. Its callback increments a local counter and would return `SearchError::CorruptIndex { detail: "X01 callback must not win".to_owned() }` using the current variant shape. Require the outer error `SearchError::Segment(ZeroFrequency { doc_id: 7 })` and counter0. Reuse the **same** budget for `SegmentCandidateLedger::new`, `reserve(1,16)`, `release(1,16)`, `finish()`; require all balances0. This is a genuine decoder-before-callback check.

**Allocation proof:** actual strict unscored execution requires `postings_moves()==1`, `postings_rejection_fallbacks()==0`, `converted_rows()==0`, callbacks3. Do not use `inplace_preserved()` for NoScores; its hooks are eager-scoring-only. Add a separate labelled shared-helper probe: real `build_leaf_data` for the three-live mask; capture the sole term Vec pointer/capacity; call actual `take_strict_one_term_postings(&mut leaf_data,false)`; require unchanged pointer/capacity, exact `[(0,1),(1,1),(2,1)]`, and empty source Vec. Drop both buffers, release the returned leaf charges3/48, finish/drop the ledger, require zero balances. Describe this accurately as a direct shared move-primitive proof combined with end-to-end move counters, not an end-to-end pointer observation.

Use a fresh work meter for every shape/error/control row; do not reuse the already charged late-corruption meter. For the two-leaf and empty-positive-set rows require exact `CorruptIndex { detail: "single-term postings eligibility mismatch" }`. For the absent summary require `snapshot live summary segment index is missing`; for the short summary require `snapshot live summary slot count mismatch`. All four rows require no callback, zero scorer activity and zero ledger balances. Preserve the existing typed error variants.

Prepare scored statistics from the actual three-live view before the measured scorer interval. Require scored IDs exactly `[0,1,2]` and the D-local frozen scalar expression below, then reset all observers before the generic unscored attempt. Its returned score carriers must have `to_bits()==0`, not merely equality with floating zero (which also accepts negative zero). Require generic IDs exactly `[0,1,2]`, not only equality with scored output. No score/statistics setup may leak into a supposedly zero-work interval.


Additional exact accounting details: zero-live execution may move its empty sole-term Vec, so do not invent a zero-move requirement for that row. For three-live strict execution, `strict_membership_observations()==3`; the eight physical postings are established by fixture contents and scanned-work charges, not by that membership counter. Construct the generic budget from default `SearchLimits` changed only to `with_max_segment_candidate_entries(9)` and `with_max_total_candidate_bytes(384)`, then `CandidateBudget::new(&limits)`. Keep unrelated limits permissive. The scalar facts for each prepared scored hit are `(tf,df,n,dl,avgdl)=(1,3,3,1,1.0)`. Existing independent helpers are private in sibling modules. Explicitly copy this frozen expression into X01 or a D-local helper in its own `c2_physical_tests` module, evaluated before the measured interval:

```rust
let expected = (1.0_f64 + (3.0 - 3.0 + 0.5) / (3.0 + 0.5)).ln()
    * (1.0 * (1.2 + 1.0))
    / (1.0 + 1.2 * (1.0 - 0.75 + 0.75 * 1.0 / 1.0));
```

Compare every scored hit’s bits with `expected.to_bits()`. Preserve other helpers’ visibility and bodies; do not call production BM25 or `FieldStats::bm25_score`. The prepared strict scored control’s full positive score tuple is `(0,0,0,0,3,0,3)`; its generic/single-term route scorer counters remain zero because this wrapper scores directly. Do not demand positive route counters for that specific control.

For the four shape failures, actual work is32 for two leaves and16 for each of empty positive/missing summary/short summary; leaf validation precedes those guards. Require these values when printing the row measurements, not zero decoder work. Preserve the returned generic carrier Vec's existing accounting boundary: the segment ledger is already released; do not change production accounting because that Vec still exists.


### 4.2 Q02: restore the exact 24-search schedule

Keep K3, doc_id ASC and full `[doc_id,body,n]` projection. Use `documents(M)`/`other_documents(2,M)` with **grp/common**, not the current body-term substitute. Every response gets §3's full oracle and immediately captured route/score counts.

| Block | Fixed attempts | Required route/result |
|---|---:|---|
| M=0,1,3,4,5, each Legacy then NoScores | 10 | One-commit identity Some(1)/0; n=M+2, df=M, tf1, dl=avgdl1; literal keys0..min(M,3); strict only M5, generic at M4=K+1; NoScores score tuple0 and strict-df proof count1 |
| Real delete mask and held PIT | 4 | Original10 common keys; delete0..5 and commit; new Some(2)/0 total4 keys6,7,8 at K3, generic; old Some(1)/0 total10 keys0,1,2, strict; each owner also CountOnly with same total, no strict proof/ordinal/candidate work |
| Five independent M12 controls + one comparison each | 10 | Total12, keys0,1,2, complete continuation/fields, no scores; controls below |

Keep the existing real masks and B/C/B3 control logic. Add the missing B1 pair and complete every response/observation. Replace only the ForceLegacy block’s `body_documents`/body query with the prescribed common-term fixture so all five controls use the fixed same corpus.

Native M12 controls use fresh one-segment `documents(12)` and `grp/common`. Native identity Some(1)/0. Copied B1 snapshots use None/0 and their own snapshot bindings. The five controls are independent, not a cross-product.

1. **ForceLegacy:** reset, then arm `c2_observation::ForceLegacy::apply()`. The request uses the generic scoreless route. Drop control; reset and repeat on the same snapshot, requiring strict route and identical same-mode response.
2. **B forced validation:** before measured requests, ordinary DocFreq traversal of grp/common through terminal EOF on the same owner primes certification. Drop traversal, reset, then arm `perf07b_observation::ForceValidationGuard::arm()`. Forced request: position_varints60, position_bytes60. Drop guard; reset and repeat on that owner: both0 plus a cache hit. Record the complete B Counts object for both; do not infer cache use from elapsed time.
3. **C forced local:** assert the real native owner has `Some` mask of length12 with all flags true, then prime `prepared_effective_live_docs(0,&guard)` on that owner. Drop setup handles as allowed by ownership, reset, then `ForceCLocal::install()`. Forced `(decode_flags,intersection_flags,summary_scan_flags)=(12,12,0)`; normal same-owner comparison `(0,0,0)`; complete same-mode response equal.
4. **Actual B1 ResourceBudget refusal:** copy the committed M12 container using `CopiedSegment::parse`. Create a fresh permissive `p07a_snapshot` with metadata cap256MiB; acquire its real guard and prepare effective live docs once, with no query/postings/key/ordinal setup. Measure actual retained U via `metadata_used()` and actual physical live-cache retained capacity. Obtain `metadata_budget_handle()`, read its actual cap, reserve exactly `cap-U` through `MetadataMeter::reserve`, and assert usage==cap. With the admitted guard invoke real `prepare_keyword_ordinals` for doc_id: exact `NotAvailable(ResourceBudget)`. Drop pressure, assert usage==U; second real ordinal call remains sticky ResourceBudget and usageU. Drop temporary setup handles, reset; primary NoScores succeeds with B2 preparations1/fallbacks1/Ready0 and generic route. Healthy comparison uses a **new identical permissive snapshot**, producing Ready and strict execution. Never set reader cap=U: construction peaks above retained U. Do not discover/tune a limit from a failed search or replace refusal with ForceLegacy.
5. **Actual B3 allocation refusal:** fresh native M12 with existing `linear_config()`; exact-set configuration is forbidden for this row because it bypasses the intended key-directory binding. Reset, create `B3ProbeReset::new()`, install the existing `BeforeHashAllocation` callback returning `RefuseAllocation`, with the existing `Rc<Cell<usize>>` fired counter. Primary must show fired1/build_attempts1/directory_builds0/preflight_fallbacks1, owned fallback segments `[0]`, strict route1/evaluator1/callbacks12. Drop/reset the probe. Healthy comparison uses a **new identical native owner**, same linear config, ordinary successful directory build and complete literal response; refusal is sticky on the first owner.

Print/retain the actual search count24, each control's captured observations, B1 U/cap/pressure/capacity/usage transitions, and B3 fired/build/fallback values. Enumerate certification/live/reader/two-ordinal setup probes separately. Do not claim24 because a loop bound says24; increment a request counter at each actual search and require the intended category counts10+4+10.

The B1 controlled snapshot and healthy copy have no native mutation-state mask and report generationNone/view0. This is intentionally a different owner topology from the native C control; do not transfer its zero-intersection expectation to native data. Retain actual B1 U/cap/physical capacity from setup, and obtain the cap from the real budget handle. `cap−U` must be checked and positive; inability to establish this exact pressure recipe is a scoped stop, not permission to search for a cap by repeated failing queries.


### 4.3 Q06: restore real-byte probes, competing-error precedence, and 38 searches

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

Total: first block16 primary+8 recovery=24; competing block6 primary+6 recovery=12; phrase2; **38 searches**. Ordinary probes are separate. The existing malformed-column row must include lazy D too. F1 already added cap and recovery calls, but bound the caps to pristine native data and duplicated absent recoveries. Replace that competing block with the exact six primary/recovery pairs below; do not append more calls or obtain38 through unrelated requests.

For each failing queried-postings attempt, capture complete B Counts before recovery: no `fully_validated_finishes`, `inserted_keys`, or new cache admission attributable to that incomplete cursor; no candidate/key callbacks; zero seven-element BM25 tuple. Do not assert that no byte was read: the exact required read boundary is part of the test. F/P must win over the later key fault. CountOnly's eager column-admission error is preserved even though it does not sort.

For every pristine recovery use the same request shape/high limits appropriate to that row and the complete native/copy identity oracle. Phrase success alone does not prove positional work: explicitly assert captured B positional counters >0 on cold and warm Full traversal. No new certificate/reader-validation policy is authorized.

**Mandatory fixed cap binding.** Retain the checksummed P bytes (doc29 zero position length) separately from their query owners. For each of NoScores and CountOnly, create one fresh `c2_f1_snapshot` from those same P bytes. Construct `UnifiedSearcher::new(&that_p_snapshot,&fixture.schema,&fixture.registry,cap_limits)` with existing default duplicate configuration. Do **not** use `fixture.searcher`, which binds to pristine native bytes, and do not use `c2_f1_run_snapshot` for a capped primary because it hardcodes default limits. No ordinary probe/healthy common traversal may warm that query owner before the measured call. Assert the fresh owner’s generationNone/view0 and dictionary df30 during prescribed setup without opening/traversing its postings.

Then reset observers, execute the real capped common query, and capture B counts immediately. Require error limit5/requested6, position_varints30 and position_bytes30, no cache hit, no terminal validated finish/insertion/new cache admission, no key/candidate callback, and seven zero score counters. Each common posting has one occurrence with five one-byte position fields; the sixth posting is decoded before the occurrence charge rejects requested6. The late fault at doc29 is not reached. A second independent ordinary probe traversing P to its actual late error establishes that this is truly corrupt data, not a high-level injected error.

Implement the competing schedule in this exact order, each primary immediately followed by a matching-mode pristine high-limit recovery:

1. malformed-column+P+D / NoScores common → healthy NoScores common;
2. malformed-column+P+D / CountOnly common → healthy CountOnly common;
3. fresh P owner + cap5 / NoScores common → healthy NoScores common;
4. independently fresh P owner + cap5 / CountOnly common → healthy CountOnly common;
5. P / NoScores absent → healthy NoScores absent;
6. P / CountOnly absent → healthy CountOnly absent.

Delete the detached duplicated recovery loop. Retain the first24 and last2 phrase calls. Count actual38, and label corrupt32-document copied owners as None/0 versus the original pristine native recovery owner as Some(1)/0. For absent successes, require no queried-postings position work and complete empty response; do not confuse zero matches with permission to skip eager reader validation.

Build each ordinary corruption probe from a separate owner from all query owners. F/P/F+D/P+D readers admit normally; direct relevant postings traversal reaches its exact F/P error, and separate direct key access establishes D where present. The column+P+D container fails ordinary reader admission with the exact keyword InvalidUtf8; it cannot have an admitted postings probe on that same malformed container. Prove its constituent P and D mutations using their separately built component containers and preserve the shared rebuilding/checksum structure. A separate field/probe outcome must not be misreported as an admitted malformed reader.

The valid phrase fixture remains six native documents with alpha-beta on even keys0/2/4, K3, total3,Some(1)/0, full `[doc_id,body,n]`, scoresNone, no aggregation and **no continuation**. Both first and repeated Full traversals must record positive position_varints and position_bytes. Do not force a DocFreq cursor or bypass ordinary phrase execution to produce those observations.


### 4.4 Q07: real normless unrelated corruption and unchanged siblings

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

## 5. Complete the existing query, cancellation, output and batch oracles

### 5.1 Q01: 100 requests with independent output and work proof

Preserve the repaired actual100-call total, two-commit20-document corpus and existing ten query rows; finish the per-request work/token/repeat assertions without adding oracle searches. Every document has grp/common, n=i, nine-byte key/doc_id `doc%06d`; even body `alpha beta`, odd `gamma delta`. Projection `[doc_id,body,n]`, K3, explicit doc_id ASC/DESC. Known identity Some(2)/0.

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

### 5.2 Q03: correct the two unused table entries; complete existing page oracles

Keep the existing rank/tag table and six literal orders. In `perf07d_q03_sort_value`, change only tag-MIN index6 from `keyword("é")` to `keyword("z")`, and tag-MAX index1 from `keyword("a")` to `keyword("z")`. UTF-8 keyword ordering has z before é; input tag6 is [é,z] and tag1 is [a,z]. Preserve the other entries. Assert these two literal helper outputs directly inside Q03 (no extra search or test body) so the helper itself cannot retain incorrect unused entries. The currently exercised page-end values below remain unchanged. Projection `[doc_id,n]`, grp/common, K2, two commits, Some(2)/0,total8. Each sort×Legacy/NoScores has exactly four pages of two hits: 48 page requests,96 hit checks,36 tokens. Legacy score uses tf1,df8,n8,dl1,avgdl1. NoScores scoreNone and seven zeros per page.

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

### 5.3 Q04: preserve the CountOnly zero proof; finish aggregation and edge oracles

Keep the nine aggregate requests: three demands×global Count/global Sum(n)/group-by-columnar-n Count+Sum. Query And(alpha,n>=10), matches10/12/14/16/18,total5,Some(2)/0. Use real `search_with_batch_aggregation_retained`, fresh high `BatchExecutionMeter` per attempt and explicit release of returned retained bytes.

For both hit-bearing modes, literal first keys10/12/14 and full `[doc_id,body,n]`, correct score policy and continuation. CountOnly has empty hits/cursor. Global Count=5, Sum=70; grouped result has exactly five ordered n groups10,12,14,16,18, each count1 and sum=n, correct components/encoded key and frequenciesNone. Compare the entire existing aggregation result structure, including absence of unused components/frequencies. Independent encoded keys are `[0]` for global aggregation and `[1,4,2,n,0,0,0,0,0,0,0]` for each n in10,12,14,16,18 (one component, I64 type tag4, present-value tag2, eight-byte little-endian n). Use these literal bytes, not production aggregation key encoding. Use fixed numeric group expectations; do not compute the oracle through production aggregation.

The F1 CountOnly aggregate seven-zero check is already correct: preserve it and the NoScores check. Apply the shared per-attempt observation protocol to all remaining aggregate/edge work. Legacy positive controls must still show actual scoring.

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

### 5.6 Q08: preserve the corrected mode and complete concurrent-owner checks

Preserve F1’s explicit NoScores demand on the empty hit-bearing request; that mode repair is complete. Keep eight edge attempts: NoScores and CountOnly for empty, singleton-match, singleton-absent, after-real-delete. Totals0/1/0/0; complete fields/score/cursor/identity/aggregation policy. Empty `Fixture::new(&[Vec::new()])` is an actual empty first commit: Some(1)/0, not an uncommitted None generation. Singleton match/absent are Some(1)/0; after delete/commit/first refresh is Some(2)/0. Singleton NoScores uses its existing `[doc_id]` projection: exactly the one literal Keyword field, None score and no cursor.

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

Preserve the existing D three-field batch fixture and request/policy helpers; they already match the approved two-commit20-document corpus. Preserve the now-correct Legacy slot0 f32/field assertions. Strengthen the still incomplete NoScores slot, aggregation shape, private handoff/error checks and measurements in `perf07d_batch_verify` and the existing B01 body.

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

Print actual F, hit-slot bytes,121,R and each run’s asserted five-slot outcome vector. The four public batches mix demands, so a cumulative batch-wide score tuple is not a per-slot zero-work proof: observe NoScores and CountOnly separately in the prescribed private single-slot calls below. Preserve all policy dimensions: QueriesPerBatch64, BatchAggregate2^32, BatchMemoryBytes2^30, specified response ceiling.

Within B01, private `execute_slot` checks use fresh high `BatchExecutionMeter`, contextNone, first NoScores then CountOnly+Count. Full response assertions apply. Require retained bytes equal independent797+9F or121, memory delta equal retained, and production `response_bytes` equal that independent amount; release retained and require current memory0. Add the missing invalid-demand `execute_slot` attempt with default empty sort, positive alpha and NoScores: exact N2 error, unchanged current memory and value0. This is four public batches plus three private slot calls, labelled separately; no added test bodies.

### 5.9 B02: the actual eleven-call pinned schedule

Retain real `execute_batch_pinned` through `perf07d_pinned`, fixed now1000µs/deadline10000µs, existing high policy and empty capabilities. Every query's own `pit` field remains None and inherits the shared retained PitHandle. Preserve the real stale-PIT error assertion, but use the correct same-demand token for that row. Save a clone of call1’s NoScores token; remove the redundant `first_no_scores` query. The current extra query plus appended stale row is12 actual calls; repair it to11, do not just change a printed total. Retain the original PIT through mutation/reopen rather than pinning a replacement old handle.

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

## 6. Finish both real-boundary oracles without changing topology

Edit only D-specific bodies/helpers in the two existing integration files. Original B/C helpers, tests, assertions and evidence stay byte-identical. Reuse their existing pure input-derived body/scalar helpers read-only. Do not expose library cfg(test) counters to integration builds; structural-work proof is supplied by the library suite, while these tests exercise real public responses, storage and provider counts.

### 6.1 Common fixed eight phases

Keep the existing sequence: (1) old first, (2) old repeat, (3) mutated first, (4) mutated repeat, (5) held-old after mutation, (6) compacted genuinely cold first, (7) compacted repeat, (8) held-old after compaction. Each phase runs NoScores alpha and beta walks, then canonical CountOnly alpha/beta. Only phases1/3/6 add one Legacy alpha first-page control, **after** the new-mode requests. Preserve held owners until phase8.

Every successful response must check total, literal phase identity, aggregation absence, exact page length/keys, complete ordered projected values and score policy. Every token must check presence at that exact page, binding, last key, literal sort tuple and last_scoreNone. No adaptive cursor-terminated loop. Increment per-hit/cursor evidence counters only after the complete check passes, including Legacy controls.

### 6.2 Filesystem I01

Preserve `reopen_scoring_corpus("perf07d-i01",9,4)`: its argument4 is the split point, so this creates **two** committed segments, old generation2/view0. Old alpha keys s0000..s0008; beta empty. Input tf `[1,2,3,4,1,2,3,4,1]`, lengths `[1,3,5,7,5,2,4,6,4]`, total length37,n9,alpha df9.

Real mutations stay delete s0001/s0004/s0007, upsert s0003 body→`beta beta`, insert scoring document9, commit/first refresh. New generation3/view0,document_count7; alpha keys s0000/s0002/s0005/s0006/s0008/s0009,total6; beta s0003,total1; total field length24,n7,alpha df6. Actual local compaction publishes generation4; subsequent mutation-free commit is a local no-op; fresh FsDirectory opener is generation4/view0,one segment,seven documents. Replace discarded compaction/commit results with exact lifecycle assertions: compact is non-no-op at generation4, documents7, segments_merged3 (two original segments plus the one mutation segment); following commit is no-op at generation4 with documents0/segments_added0. Fresh reopen must be Some(4)/0,one segment,seven documents. Read actual current outcome field names; do not change their API or conflate the local no-op with the separate remote publication topology.

Keep the new D-only fields/body helpers and existing `mutated` flag. Extend only `D01Ctx` with literal expected generation/view. Old contexts use2/0/false, new3/0/true, compacted4/0/true. Assert snapshot identity once against these literals and every response against those expected values.

Replace `d01_walk`'s `loop`/20-page cap with `expected_keys.len().div_ceil(3).max(1)` fixed iterations. For page index p, expect the exact slice `[3p..min(3p+3,len)]`, including zero hits for the empty walk. Token exists iff p+1<page_count; final token absent. A present token has last literal key and `[SortValue::Value(FieldValue::Keyword(last_key))]`.

The entire ordered field vector for each expected key is:

```text
[("doc_id", Single(Keyword(literal_key))),
 ("body",   Single(Text(expected_body)))]
```

`expected_body` is `beta beta` only for mutated s0003, otherwise existing input-derived `scoring_body(index)` from the literal key's declared index. It must not be read from the returned hit or stored reader. Keep no-score None assertions.

Preserve its newly correct full fields/scalar checks. Complete `d01_legacy_control` with literal metadata/aggregation, mandatory token presence and own binding in addition to those checks: old alpha first keys0/1/2,total9,df9,n9,length37; new/compacted alpha first0/2/5,total6,df6,n7,length24. Each has three hits and a token. Move the three per-hit increments into the helper after full assertions; remove unconditional caller `c.hits += 3` so no double counting occurs. All response counts remain unchanged.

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

## 7. Evidence corrections, classification and final proof

### 7.1 Preserve history; publish precise corrections

Do not edit `docs/pr-artifacts/perf-07-d/`, `perf-07-d-f1/`, or any earlier B/C evidence. Create `docs/pr-artifacts/perf-07-d-f2/evidence/f1-corrections.md`. Its exact required entries are:

| Historical statement | Verified correction / F2 disposition |
|---|---|
| Q02 forced C `(12,0,0)` in original F1 plan | Plan-author oracle error for native masked fixture; approved `(12,12,0)` with explicit all-true mask proof; warm remains0 |
| Q06 cap observed zero positional reads as a plan conflict | Wrong pristine already-certified owner was measured; fresh corrupted-P owner is required; original30 boundary remains correct |
| F1 Q06 “38 searches” | Source at F2_BASE has40; duplicate absent recoveries plus wrong cap binding; F2 finite corrected schedule38 |
| F1 B02 “call11” | Source at F2_BASE has12; redundant NoScores query and Legacy token used in stale row; F2 removes extra call and uses saved first NoScores token |
| Q01 work-elision/repeat/cursor-tuple closure | Actual100 calls were fixed, but those assertions were still absent; cite exact completed F2 assertion locations and receipts |
| Q05 “P retained”; B01 F/R measurements | Final F1 raw has test-name success only, no printed actual P/F/R; preserve it as executed F1 evidence, add actual F2 values and command labels |
| Q06 warm phrase positional-work closure | F1 checked successful results but did not capture positive positional counters; F2 adds both cold/warm observations |
| I01/RF01 “oracles strengthened” | I01 partial; RF01 file unchanged; list exact F2 response/lifecycle assertions |
| F1 four-item incomplete disclosure | Additional X01 mask shadow, Q01/Q03/Q04/Q06/Q08/batch/integration/evidence gaps were present; give full closure mapping |
| Coverage parser provenance | F1 parsed values are numerically correct but parser receipt is absent; do not fabricate a past receipt; record the F2 parser execution |
| Old roadmap QA18-blocked line | Historical state; canonical lock/build now repaired; append dated current status rather than rewriting the old result |

The F1 coverage totals really are default89,350 lines/5,259 missed/94.11% and all-features90,860/5,674/93.76%; branches unmeasured. Preserve those historical values. Future F2 totals must be freshly measured and parsed, not copied or assumed equal.

The original RED was genuinely recovered, not replayed. Its commit is `742b8905ce96de4c2b8362ede3a1fc94e0d5bb62`, tree `7e88b3e6fb432f2b3757c7cc95caeaea14445437`; raw964bytes, SHA-256 `c3b4cb512d668383562cab00f7776a13e6697804c185fcdbe056fdb5a824561a`, with successful build, one selected/failed R01, exit101 and `(1,1,3)!=(0,0,0)`. Link its existing recovered record; do not invent another RED phase for these test repairs.

The selected-probe lock at F2_BASE has SHA-256 `b84b010a4b8245946f114510bf63796273500e5fd984a4c5825e659ae5aa73fb`. Preserve that exact file. The historical approved patch hash is `0fb1a71739f7eca6021611b4c4973fdf9dbf1b5c8017b3d89ecad4583c48b1e7`; no lock regeneration is authorized in F2.

F1's first freeze `62a98dab550436fcc97bf4827f58c48c2c76a75b` had four retained Clippy failures from `manual_range_patterns`. Final `929e20d2…` mechanically corrected the test pattern and reran the full accepted matrix. These are disclosed superseded failures, not unresolved final local gates. Do not delete them or present them as evidence against the valid final source freeze.

### 7.2 Assertion-to-execution matrix and measurements

Create a row for every subcase, with these columns: `case_id`, `invariant`, `source_function/assertion_anchor`, `fixture/owner`, `expected literal/error/counters`, `actual captured values`, `command_label`, `receipt before/after commit`, `raw excerpt location`, `result`. All cases required by §§4–6 must appear. Do not close a case using only a test-name pass or a source line; both assertion presence and executed final-source evidence are required.

`measured-values.md` must retain actual X01 work/ledger/handoff values; Q01 pass/category counts; Q02 all controls/B1 usage/B3 fired values; Q03 attempts/successes/hits/tokens; Q04 query/probe counts; Q05 actual P per mode and derived/actual request totals; Q06 categories and actual B snapshots/cap30/phrase-positive values; Q07 categories/sibling score tuples; Q08 edge/worker/parent counts; B01 actual F/R and retained/released values; B02 eleven labelled calls; both real integration category totals/provider pairs. These numbers come from final raw output after assertions, not a planned matrix pasted into a report.

An observation record may be one compact per-case or per-category structured line or human-readable line under `PERF07D_F2 <ID>`; use existing Debug output for Counts when complete fields are required. No new serialization dependency or production telemetry is authorized. Print only once per verified row/category, not per posting/document.

### 7.3 Source and archive integrity

Before delivery, require all of the following:

1. `git diff --name-only F2_BASE F2_TESTED -- . ':(exclude)docs/**'` equals the five-path allowlist, or a strict subset only if a listed path genuinely required no changes and all its prescribed assertions already existed at F2_BASE (RF01 does not qualify for that exception). Every Rust hunk lies in the allowed D-only regions.
2. Production prefix/module code, controls, shared helpers, all B/C and pre-D bodies, all A01–A03/R01, all of `score.rs`, and all manifests/locks/workflows remain byte-identical to F2_BASE. Verify by actual diff/region extraction, not by “test-only” commit wording.
3. Extract R01 using the exact historical function/attribute anchors and require historical SHA-256 `40b91f502c27a9a0f8fbf5b5a775d83b74c4bb2cbc48bfb9bbf9646e19ab5856`. Frozen witness must be byte-identical at original RED, original tested, F2_BASE, F2_TESTED and H_F2. Do not add rustfmt skips or edit a previous witness to make formatting pass.
4. Historical artifact directories have zero diff; the canonical lock hash matches. All sixteen D library body names are unchanged. No hidden extra search in assertion helpers changes the finite totals.
5. All final local acceptance command JSONs record actual clean `F2_TESTED` SHA/tree before and after, `command_executed=true`, exit0 and `immutable_source_verified=true`. Earlier/different-source commands are separately labelled baseline/development/superseded.
6. `git diff --name-only F2_TESTED H_F2` contains only `docs/`; the non-docs diff is empty. Archive a sorted non-docs blob manifest at both commits and prove equality, including the five edited files and all protected source/configuration. Do not rely on just a handpicked five-file comparison to hide an extra change.
7. `git diff --check` succeeds on F2_BASE→F2_TESTED, F2_TESTED→H_F2, F2_BASE→H_F2, BASE_D→H_F2 and the working tree. If exact raw logs contain whitespace that Git rejects, retain them losslessly encoded; never strip/normalize purported raw evidence.
8. `manifest.json` lists every committed F2 artifact except itself with relative path, byte length and SHA-256; deterministic path sort. Explicitly label the manifest schema and F2_TESTED commit/tree. A simple object with `schema_version:1`, `source:{commit,tree}`, and `files:[{path,bytes,sha256}]` is fixed for F2. Generate using standard Python hashlib; no custom hashing implementation.
9. If encoded logs are necessary, use `encoding.json` entries with `original_path`, `encoded_path`, `decoded_bytes`, `sha256`, `round_trip_verified:true`, matching F1's established policy. Strictly decode and verify every entry against the original; verify each command JSON points to its exact decoded raw bytes. No invented/unavailable log is acceptable.
10. Retain one explicit final adversarial self-review per I1–I8. Challenge the known escaping wrong implementations; cite concrete assertions and final raw evidence or an unresolved gate. Overall coverage is not a substitute.

### 7.4 Failure classification

Classify a failed mandatory gate as introduced test regression, newly exposed feature/production defect, deterministic pre-existing failure, nondeterministic/flaky failure, or environment/harness failure. A pre-existing claim needs reproduction with the same command and topology at the relevant immutable baseline; a flaky claim needs actual distinct outcomes. “Unrelated” alone is insufficient.

Mechanical mistakes within the allowed D test design may be fixed under the matrix, with failed diagnostics retained. A different literal/error/work/resource result after the exact fixture and observer ordering are proven is not permission to tune the test or patch production. Stop that affected row and preserve a minimal reproduction. Execute independent authorized work. Hosted success cannot replace required local or real-service acceptance, and baseline success cannot replace final-source execution.

## 8. Ordered execution and authoritative commands

### 8.1 Preflight and baseline

1. Read the required current repository instructions and inspect fresh `origin/main`, PR138 metadata, remote `dev/perf-07-d` and its diff. Require PR head exactly F2_BASE and draft/open/unmerged before editing. Record current CI and its actual checkout identity.
2. Preserve foreign tracked/untracked work. If the existing checkout is dirty, create a task-owned isolated worktree at F2_BASE; do not stash/reset/clean the foreign work. Record the exact path and branch ownership. Never push a detached HEAD accidentally or force-push to bypass another update.
3. Record `git status`, full SHAs/trees, toolchain versions, workspace members/features, disk usage, and known service/runtime availability. Inspect fresh main's non-docs delta from the pinned main. Docs-only main drift is recorded without rebasing; production drift blocks merge-integration closure while independent test work can continue.
4. Copy this document byte-for-byte to `docs/pr-artifacts/perf-07-d-f2/PERF07D_F2_DETAILED_FIX_PLAN.md`, and copy the unchanged recorder/parser as below. Create the worksheet and decision register; do not modify production to “challenge” the plan.
5. Run the four baseline commands at F2_BASE using the recorder. The already verified F1 QA/RED archive is reusable as baseline evidence; no broad historical campaign is required. Baseline new assertions do not exist yet and must not be claimed as passed.

### 8.2 Implement in this order; checkpoints do not require permission

1. Establish D-only per-request observation and complete-response helpers with no hidden requests. Retain the fixed sixteen-body inventory and every already-correct assertion.
2. Repair X01 scope, exact cap/ledger/handoff and remaining row observations (§4.1). Apply the two Q03 literal table fixes (§5.2).
3. Finish Q02 control/mask/full-result proof including actual B1 and the explicitly corrected C oracle (§4.2). Repair Q06 owner binding/probes/pairs/observations (§4.3).
4. Implement the Q05 two-field fixture and exact isolated limits/cancellation measurements (§5.4–5.5). Complete Q07 real normless corruption and direct siblings (§4.4, §5.7).
5. Complete Q01/Q03/Q04/Q08 outputs/observations without additional queries (§5.1–5.3, §5.6). Finish B01 handoff/slots and B02 exact eleven-call schedule (§5.8–5.9).
6. Finish the two integration oracle/lifecycle deltas (§6), preserving real topology. Review per-case counters before expensive final QA; merely invoking a body is not row completion.
7. Run focused development tests as needed to resolve actual failures. Store diagnostic raw output and actual source identity. Do not claim dirty-development runs as final immutable acceptance. Routine compile/import/borrow/format corrections within the exact design are automatic; semantic surprises follow the matrix.
8. Complete the pre-freeze worksheet/source diff audit. Commit the allowed source/test changes and F2 plan as `F2_TESTED`. Record full SHA/tree. From this point, run all final gates in §8.4–8.6 on this clean commit, without concurrent source/evidence mutations.

If a later lint/test fix changes tested source, keep old receipts as superseded, make a new clean F2_TESTED and rerun the complete prescribed final acceptance set. Do not copy old receipts under the new SHA. Finish only when the final source and all final receipts agree.

### 8.3 Recorder setup

Run from the accepted task worktree. Use these task-specific variables; do not replace HOME/home/CODEX_HOME.

```sh
PERF07DF2_ROOT="$(git rev-parse --show-toplevel)"
PERF07DF2_BASE=3a94d6abef12e1e1976d7b22521cf9cd39dd538b
PERF07DF2_ARTIFACT="$PERF07DF2_ROOT/docs/pr-artifacts/perf-07-d-f2"
PERF07DF2_EVIDENCE="$PERF07DF2_ROOT/target/perf07-d-f2-evidence-$(date -u +%s)-$$"
mkdir -p "$PERF07DF2_EVIDENCE/commands" "$PERF07DF2_ARTIFACT/evidence/scripts"
cp docs/pr-artifacts/perf-07-d-f1/evidence/scripts/record_command.py \
  "$PERF07DF2_ARTIFACT/evidence/scripts/record_command.py"
cp docs/pr-artifacts/perf-07-d-f1/evidence/scripts/read_coverage_totals.py \
  "$PERF07DF2_ARTIFACT/evidence/scripts/read_coverage_totals.py"
cmp docs/pr-artifacts/perf-07-d-f1/evidence/scripts/record_command.py \
  "$PERF07DF2_ARTIFACT/evidence/scripts/record_command.py"
cmp docs/pr-artifacts/perf-07-d-f1/evidence/scripts/read_coverage_totals.py \
  "$PERF07DF2_ARTIFACT/evidence/scripts/read_coverage_totals.py"

perf07df2_record() {
  PERF07DF2_LABEL="$1"
  shift
  python3 "$PERF07DF2_ARTIFACT/evidence/scripts/record_command.py" \
    --root "$PERF07DF2_ROOT" --out "$PERF07DF2_EVIDENCE/commands" \
    --label "$PERF07DF2_LABEL" -- "$@"
}
```

In prose commands, `F2_BASE`, `F2_TESTED` and `H_F2` denote the full recorded commits, not literal Git ref names. After creating each commit, set task variables `PERF07DF2_TESTED` and `PERF07DF2_HEAD` to its actual `git rev-parse HEAD` output and use quoted variables in shell comparisons. Never guess their values.

The existing recorder permits untracked docs but refuses dirty tracked source/unexpected untracked non-doc input. Preserve this behavior. No acceptance command may mutate tracked artifacts while running. Every label is unique; a rerun gets a suffix and documented supersession. Command arguments are passed as argv, not one shell string. Wrapper125 or `immutable_source_verified=false` is not a passed gate. When reproducing a failure on another worktree, invoke the unchanged recorder with that exact root; never quietly change the global wrapper root.

### 8.4 Baseline, inventories and focused final gates

All commands below run through `perf07df2_record`, or the unchanged recorder with an explicitly different baseline root. Keep baseline and final output separate.

| Label | Exact command | Required evidence |
|---|---|---|
| base-d-serial | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=1` | F2_BASE only;16 selected/pass; known incomplete assertions remain incomplete |
| base-physical | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1` | F2_BASE18 pass |
| base-qa18 | `cargo +1.98.1 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | F2_BASE exit0; canonical lock unchanged |
| base-probe-msrv | `cargo +1.85.0 check --locked --manifest-path benchmarks/pr15i_b/selected_probe/Cargo.toml` | F2_BASE exit0; canonical lock unchanged |
| inventory-lib | `cargo +1.98.1 test -p quervant-core --lib -- --list` | F2_TESTED1284 names; exact16D bodies |
| inventory-lib-all | `cargo +1.98.1 test -p quervant-core --all-features --lib -- --list` | F2_TESTED1326 names; same16D bodies |
| inventory-fs | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --list` |18 bodies |
| inventory-rf | `cargo +1.98.1 test -p quervant-core --all-features --test pr15g_b_rustfs -- --list` |5 bodies; listing is not real execution |
| d-serial | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=1` |16/16 plus all actual F2 measurement/category summaries |
| d-parallel | `cargo +1.98.1 test -p quervant-core --lib perf07d_ -- --nocapture --test-threads=8` |16/16; independent thread-local observers, same complete rows |
| b-regression | `cargo +1.98.1 test -p quervant-core --lib perf07b_ -- --test-threads=8` |20/20 unchanged |
| c-regression | `cargo +1.98.1 test -p quervant-core --lib perf07c_ -- --test-threads=8` |14/14 unchanged |
| physical | `cargo +1.98.1 test -p quervant-core --test perf06_c2_physical -- --nocapture --test-threads=1` |18/18; named D I01 actual47success/73hit/15token/stale1 with all new assertions |

Validate exact fully qualified D names against F2_BASE and Appendix A. Normal default library execution has1283 passed plus1 existing ignored test; do not count the ignored body as passed. No new lock/contention injection campaign is required: observer/synchronization production code is frozen and B/C regressions still execute.


### 8.5 Real pinned RustFS harness

Use the existing authoritative integration tests, real provider adapter, ordinary test-server entrypoint, exact image:

```text
rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
```

Choose available Podman first, otherwise Docker; record version and image inspection. Unique F2 container/bucket names, loopback port19007, no host-data mount. Before launch, bind-test127.0.0.1:19007 with Python socket; if an unowned service holds it, defer this gate without killing it or changing ports. Use disposable credentials from accepted CI:

```sh
PERF07DF2_SERVICE_ID="$(date -u +%s)-$$"
PERF07DF2_CONTAINER="quervant-perf07df2-$PERF07DF2_SERVICE_ID"
PERF07DF2_BUCKET="quervant-perf07df2-$PERF07DF2_SERVICE_ID"
if command -v podman >/dev/null 2>&1; then
  PERF07DF2_RUNTIME=podman
elif command -v docker >/dev/null 2>&1; then
  PERF07DF2_RUNTIME=docker
else
  printf '%s\n' 'BLOCKED: no prescribed runtime'
fi
```

Do not run dependent launch commands if runtime/port preflight is blocked.

```sh
"$PERF07DF2_RUNTIME" run --detach \
  --name "$PERF07DF2_CONTAINER" \
  --publish 127.0.0.1:19007:9000 \
  --env RUSTFS_ACCESS_KEY=quervanttest \
  --env RUSTFS_SECRET_KEY=quervantsecret \
  rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c
```

Probe `http://127.0.0.1:19007/health` using `curl --fail --silent --show-error --max-time 2`, at most30 attempts separated by2seconds, stopping at first success. Record actual attempts, runtime/container/image identity and health response. No fake ObjectStore or skipped body substitutes for this gate.

Run serially at `F2_TESTED`:

```sh
perf07df2_record rustfs-d env \
  QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
  QUERVANT_RUSTFS_REGION=us-east-1 \
  QUERVANT_RUSTFS_BUCKET="$PERF07DF2_BUCKET" \
  QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
  QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
  --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1

perf07df2_record rustfs-regression env \
  QUERVANT_RUSTFS_ENDPOINT=http://127.0.0.1:19007 \
  QUERVANT_RUSTFS_REGION=us-east-1 \
  QUERVANT_RUSTFS_BUCKET="$PERF07DF2_BUCKET" \
  QUERVANT_RUSTFS_ACCESS_KEY=quervanttest \
  QUERVANT_RUSTFS_SECRET_KEY=quervantsecret \
  cargo +1.98.1 test -p quervant-core --all-features \
  --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1
```

First target must show5selected/5passed/0ignored, named D RF01 and complete39/27/5/stale1/provider pairs; second1realpass. Archive diagnostics on failure too. Drop all owners, retain logs, remove only the recorded task-owned container. Do not export service settings into unrelated QA or remove foreign data/buckets/services.

### 8.6 Mandatory QA01–QA18 and additional lock compatibility check

Run each through `perf07df2_record` on clean final `F2_TESTED`, serially with unique labels.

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
perf07df2_record coverage-summary python3 \
  "$PERF07DF2_ARTIFACT/evidence/scripts/read_coverage_totals.py" \
  "$PERF07DF2_EVIDENCE/commands/qa11.raw" \
  "$PERF07DF2_EVIDENCE/commands/qa12.raw"
```

Use actual filenames if a disclosed final suffix is required. Record Lines separately from Regions/Functions. Branches `0 0 -` means unmeasured. No lowered threshold, selective production exclusions, new lint allowance, disabled errors, or assertion-free coverage padding. A changed header requires the matrix's interpretation stop, not a guessed column.

## 9. Documentation, delivery and hosted evidence

### 9.1 Artifact layout and docs-only closeout

Required new layout:

```text
docs/pr-artifacts/perf-07-d-f2/
  PERF07D_F2_DETAILED_FIX_PLAN.md
  PERF07D_F2_EXECUTION_REPORT.md
  evidence/
    correctness-worksheet.md
    f1-corrections.md
    decision-register.md
    measured-values.md
    source-identities.tsv
    source-freeze.tsv
    commands/
    scripts/
      record_command.py
      read_coverage_totals.py
    superseded/              # only if F2 actually superseded a source/run
    ci-baseline/             # actual reviewed F1/current preflight observations
    encoding.json            # only if encoded raw files are used
    manifest.json
```

Fill the execution report from actual accepted receipts and complete worksheet. Report all required subrows, not just sixteen passing names. If any required row remains incomplete, list it and the exact matrix trigger/dependency; status stays BLOCKED. Do not use an evidence-phase deadline/session length as a substitute for an authorized STOP condition.

After local acceptance, append one dated subsection to `docs/PERF_OPTIMIZATION_ROADMAP.md`: historical F1 status remains; explicitly correct the C oracle, note QA18 closure, list F2 accepted source/counts, link the F2 artifacts and state actual hosted/independent-review status. Do not rewrite earlier history or mark PERF-07-D fully accepted while required gates remain pending.

Commit only docs/evidence after F2_TESTED, creating H_F2. Prove all §7.3 source/whitespace/archive conditions. No new source edit is allowed in this closeout commit; if one is needed, follow the new-freeze rule and rerun final gates.

### 9.2 Delivery on existing draft

Prepare the PR description locally using §11.3. Use a normal fast-forward push to the existing `dev/perf-07-d`. Verify remote SHA and PR head equal full H_F2, and PR138 remains draft/open/unmerged. If remote advanced independently, stop the push and preserve local commits; no force-push/rebase or silent source incorporation.

Update the existing PR body in place through a structured API or `gh pr edit --body-file` using a file with actual newlines. Do not create another PR, mark ready, merge, post extra review comments, or message other people. If a required delivery API is unavailable, retain the exact local commits/body/package and report NOT_DELIVERED; continue independent evidence work.

### 9.3 Current-head hosted CI

Observe the automatically triggered pull_request run for H_F2. Record full head_sha, event, run/job IDs, actual checkout SHA/parents/tree and conclusion. Require the five existing jobs: `rust`, `msrv`, `rustfs`, `python-benchmark-framework`, `benchmark-adapter-contract`. Preserve triggers/coverage/security/branch rules; no branch push trigger, extra workflow dispatch, rerun-to-green or cancellation of required runs is authorized.

Use at most20 observations separated by30seconds, with progress updates between waits; finish earlier if all required jobs complete. A required failure/cancellation/timeout/action-required/unexpected skip is CI_FAILED even when another job is still running. Pending/inaccessible at the bound is CI_PENDING, never success. Continue local docs/delivery safely while hosted work is pending; do not poll indefinitely or ask permission for ordinary observation.

Fetch the completed RustFS job log and retain the named `perf07d_rf01_real_rustfs_demand_cold_and_pit ... ok`,5passed/0failed/0ignored and checkout identity. A green job label alone does not establish that named body. `--nocapture` controls stdout/stderr, not whether a successful named test normally appears in the harness list; do not reuse the earlier unsupported explanation for a missing named line.

For a PR merge checkout, record the actual merge SHA and both parents. Compare its tree to H_F2; if identical, say so with proof. If only docs differ, prove non-docs equivalence. If production source differs due to fresh base changes, use the matrix: retain the actual job result but do not equate it to tested head source or silently adopt new code.

### 9.4 Post-head receipt and cleanup

Create `PERF07D_F2_TERMINAL_RECEIPT.md` in the task evidence directory after the final push/head check and bounded CI observation. Include F2_BASE/F2_TESTED/H_F2 full commits/trees; all local gate/case totals; honest status; remote/PR equality and draft state; current-head hosted jobs/checkout/named-body evidence; actual cleanup/disk; unresolved decisions and exact next step; committed evidence-manifest hash.

Keep post-head evidence in a separate task package/manifest; it cannot be inside the commit whose own SHA it describes. Do not make an endless docs-only commit cycle to embed H_F2 and its CI in H_F2. The committed report names the pending package location; the final chat and PR body link the actual accessible terminal package. Hash the receipt only after its bytes are final; write SHA-256 in a sidecar and delivery message, not inside the receipt itself.

Drop all task service owners; remove only the recorded task-created RustFS container and disposable task worktrees after preserving logs. Verify D I01/RF01 explicit workspace teardown assertions executed. Preserve foreign untracked work and all historical evidence. Check disk usage: at<60%, record no cleanup required; at≥60%, follow repository cleanup instructions only for proven task-owned assets. Do not run a broad container reset or delete someone else's work. A cleanup ownership issue is scoped and documented, not permission to destroy data.

## 10. Preauthorized decisions and exception-handling matrix

Evaluate the exact trigger before acting. AUTO-RESOLVE is permission to perform only the specified action and continue. DEFER AND CONTINUE blocks the dependent decision/gate while safe independent work proceeds. HARD STOP halts the affected work immediately; stop the whole task only if the unsafe assumption cannot be isolated. Every entry in the decision register records rule ID, observed source facts, category, action, evidence, affected gate and owner. The human Quervant reviewer owns any new design/amendment; the executor owns mechanical actions already specified.

| ID | Observable trigger / source precondition | Category | Authorized action | Prohibited action | Evidence / affected gates / owner |
|---|---|---|---|---|---|
| D01 | PR head differs from F2_BASE before editing, or remote advances before delivery | HARD STOP affected branch/push work | Read-only fetch/diff, preserve local work, request exact-base amendment | Force-push, overwrite, rebase or silently accept new source | Full refs/diff; source/delivery; reviewer |
| D02 | Foreign tracked/untracked work in original checkout | AUTO-RESOLVE | Create isolated task-owned worktree at F2_BASE and leave foreign work intact | Stash/reset/clean/commit foreign work | Status/path ownership; executor |
| D03 | Fresh main moved only in docs, PR source unchanged | AUTO-RESOLVE | Keep fixed head, record drift and checkout equivalence | Unneeded rebase or false whole-tree equality | Main diff/merge source proof; executor |
| D04 | Main has non-docs changes affecting merge checkout | DEFER AND CONTINUE | Complete F2_BASE-based independent repairs/local tests; block merge-integration closure pending review | Incorporate unreviewed production or relabel checkout | Base diff/dependent hosted gate; reviewer |
| D05 | Routine compile/type/import/borrow/format issue inside allowed D region, exact oracle unchanged | AUTO-RESOLVE | Mechanically correct to this plan, retain diagnostic, continue | New API/hook, lint exception, frozen-region edit, changed expected value | Error+diff/relevant row; executor |
| D06 | Native Q02 C owner has exactly Some(all-true12 mask) | AUTO-RESOLVE | Retain forced(12,12,0),warm(0,0,0); add mask precondition and correction record | Strip mask, alter C production, generalize to other fixtures | Visibility source/mask/work observations; I3; executor |
| D07 | X01 late row's all-live locals shadow three-live control | AUTO-RESOLVE | Scope/rename exactly that row; assert later literal3IDs and prescribed cap/work | Alter production stats, accept8IDs, remove scored reference | Scope diff/X01 outputs; I4/I5; executor |
| D08 | Q06 cap bound to native fixture or warmed probe owner | AUTO-RESOLVE | Bind fresh copied P owner per mode exactly §4.3, keep cap5/error6/read30 | Tune30 to0, bypass corruption, reuse a certified healthy owner | Owner/bytes/control/BCounts; I4; executor |
| D09 | Actual Q06/B02 calls are40/12 with specified duplicates | AUTO-RESOLVE | Apply exact paired38 / saved-token11 schedules, add actual counters | Keep extra calls and change reported totals or silently omit planned categories | Labelled call counters; I7/I8; executor |
| D10 | Q03 MIN6/MAX1 literals are current wrong entries | AUTO-RESOLVE | Change exactly to z/z and assert helper literals; preserve page schedule | Change sort semantics or unrelated expected order | Input table/literal assertions; I2; executor |
| D11 | Reset would erase an already armed ForceLegacy/stat/control | AUTO-RESOLVE | Move reset before arm, capture before drop/recovery, prove fired observation | Change observer/control implementation or omit reset | Attempt ordering; I1/I3; executor |
| D12 | B1 measured U/capacity varies but exact cap−U pressure preconditions hold | AUTO-RESOLVE | Use measured U/capacity and specified formula, assert sticky refusal/healthy new owner | Tune cap from failed queries, set reader cap=U, substitute forced route | Usage/cap/transitions/B2route; I3; executor |
| D13 | B1/B3 required probe/refusal fails to establish specified trigger | HARD STOP affected control | Retain setup/fired/usage evidence; read-only diagnose; execute other independent rows | Substitute a different refusal, clear sticky state, alter production/config to bypass | Q02 gate; reviewer |
| D14 | P or F varies but P1..4096/same-mode parity and exact formulas hold | AUTO-RESOLVE | Record actual values and execute all derived attempts/formula checks | Hardcode oldP/F or tune fixed resource equations | Q05/B01raw; I5/I8; executor |
| D15 | Cancelled CountOnly had partial callbacks before cancellation | AUTO-RESOLVE | Require Cancelled/no partial response/zero scoring, record actual callbacks | Require successfulM or invent early-cancel behavior | Q05per-attempt; I1/I5; executor |
| D16 | Exact fixture/owner/reset sequence established but literal/route/work/error/resource differs | HARD STOP affected row | Preserve raw failure, verify setup read-only, report smallest contract question | Change oracle, omit row, relabel failure or implement production fix | Relevant invariant/receipt; reviewer |
| D17 | Source mutation/fixture encoding differs from prescribed bounds/ordinary admission | HARD STOP affected fixture | Retain descriptor/bytes/admission evidence; continue independent fixtures | Guess offsets, fabricate summary/error, bypass validation | X01/Q06/Q07; reviewer |
| D18 | Canonical lock differs from expected hash or locked probe demands edit | HARD STOP lock/build gate | Record hash/diff/error; inspect without mutation; continue independent tests | Regenerate lock, update manifests or silently reapply a broader patch | QA18/probe-msrv; reviewer |
| D19 | Prescribed test exposes production defect or fix needs sixth non-docs path/shared helper | HARD STOP affected fix | Report failing invariant/source and minimal amendment needed | Production patch, observer change, new test framework or weakened assertion | Source/I1–I7; reviewer |
| D20 | Required Cargo/runtime/image/credential/network unavailable after ordinary prescribed setup | DEFER AND CONTINUE | Preserve exact diagnostic, mark dependent gate blocked, finish all independent work | Treat compile/CI/fake as real local acceptance or skip required bodies | Environment/gate; reviewer or environment owner |
| D21 | Loopback19007 held by unowned service or pinned RustFS health fails within bound | DEFER AND CONTINUE | Leave service intact, retain diagnostics, finish local work | Kill foreign process, change pinned image/port or fake provider | RF01topology; environment owner |
| D22 | Failure claimed pre-existing/flaky | DEFER AND CONTINUE classification | Same-command baseline reproduction or evidence of nondeterminism; preserve both | “Unrelated” without proof or rerun-to-green concealment | Failure taxonomy/gate; reviewer |
| D23 | Any tested source changes after F2_TESTED, including mechanical lint fix | AUTO-RESOLVE | Archive superseded receipts, new clean freeze, full prescribed final rerun | Reuse previous-source final results under newSHA | All local final gates; executor |
| D24 | Coverage parser header/schema changed or figures cannot be reconciled | HARD STOP interpretation | Retain raw; continue independent work | Guess columns, claim unmeasured branches, lower85% or exclude production | QA11/12/parser; reviewer |
| D25 | Current supported toolchain differs from pinned validation versions | DEFER AND CONTINUE for toolchain policy | Record versions/sourceCI; run prescribed available1.98.1/1.85.0 gates; request amendment if exact required gate cannot run | Silent toolchain substitution/QA waiver | Toolchain gate; reviewer |
| D26 | Unchanged adapter test warning under exactQA16 with6passed/exit0 | AUTO-RESOLVE | Disclose actual warning/result and continue | Out-of-scope warning cleanup or call it warnings-deniedClippy | QA16; executor |
| D27 | Hosted still pending/inaccessible at20×30s, no required completed failure | DEFER AND CONTINUE | Complete local/docs/delivery, report CI_PENDING/named-body status | Infinite polling, oldhead substitution, claim success | Hosted gate; service/reviewer |
| D28 | Current-head required hosted job failed/cancelled/timed-out/action-required/unexpectedly skipped | DEFER AND CONTINUE diagnosis | Preserve actual conclusion/log, CI_FAILED; mechanical authorizedfix usesD05/D23, productionissueD19 | Call failurepending/pass, rerun solely for green, weaken workflow | Hosted failure; reviewer |
| D29 | Push/body-update/head-verification unavailable after complete local work | DEFER AND CONTINUE | Keep local commits/body/package, report NOT_DELIVERED until verified | Invent remote state, switchrepository/account, sendextra messages | Delivery diagnostic; environment owner |
| D30 | Disk≥60% and cleanup would affect foreign assets | DEFER AND CONTINUE | Only proven safe task-owned cleanup; preserve/report remaining blocker | Broad reset/delete or erase historicalevidence | Cleanup receipt; reviewer |
| D31 | A known required row is unfinished but no dependency or semantic ambiguity exists | AUTO-RESOLVE | Continue its prescribed implementation/test/evidence automatically | Stop because of phase boundary/session checkpoint or request routine reconfirmation | Remaining-row checklist; executor |
| D32 | Any unlisted condition requires a semantic/architectural choice, weaker oracle or unverified assumption | HARD STOP affected work | Record exact facts/options/impact/smallest needed amendment; continue only demonstrably independent authorized work | Improvise design, generalize another exception, waive gate or claim closure | Affected invariant/gate; reviewer |

The table never waives local QA, real boundaries, source freeze, evidence integrity, performance-claim limits or user authority. If multiple rows apply, obey the most restrictive relevant invariant. Apply C's specific approved correction only under its preconditions; otherwise D16/D32 applies.

## 11. Acceptance, reviewer checklist and handoff

### 11.1 Separate mandatory acceptance gates

**Implementation gate:** only allowed D test/helper changes; production/frozen regions and canonical lock identical; exact16D/18FS/5RF inventories; compilation/fmt/clippy/QA succeed on clean F2_TESTED.

**Correctness gate:** every prescribed positive/negative/boundary/recovery case has exact assertion and executed evidence; per-request score omission, independent output/cursor/scalar oracles, actual route/refusal/cap/ledger/sibling behavior, fixed schedules and real FsDirectory/RustFS topology all pass. The known F1 gaps are closed individually. No required item is “implicitly covered.”

**Evidence/delivery gate:** true measurements and row counts in raw output, recorder/parser/source identities/manifests verify, historical corrections preserve old bytes, final non-docs freeze proven, PR head/state and hosted evidence accurately recorded, terminal package accessible. Local acceptance and hosted acceptance remain separate until all required evidence exists.

### 11.2 Reviewer checklist

- [ ] F2_BASE exactly matches reviewed pushed F1 head; fresh main and actual hosted checkout documented.
- [ ] Production Rust, score.rs/S01, A01–A03/R01/B/C, shared helpers, all locks/manifests/workflows and historical artifacts unchanged.
- [ ] X01 all-live corruption locals isolated; strict/generic/scored controls explicitly3IDs;9/384 cap;14/16/19 work; exact shape errors/cleanup; direct pointer/capacity proof and real move counters.
- [ ] Q02 actually24 requests; B1 sticky refusal/new-owner recovery; all five controls complete; C native-mask correction explicitly sourced and observed.
- [ ] Q01 actual100, isolated work proof, literal tokens and full repeats; Q03 exact Legacybits/full54schedule/two corrected helper entries; Q04 full aggregation/edge shape; Q08 isolatedworkers/full13outputs.
- [ ] Q05 exact two-field fixture; isolated limit dimensions; complete successes; all cancellation attempts zero-scoring; actual P values and derived/actual counts retained.
- [ ] Q06 cap uses independent fresh real P owner with read30, no incomplete certificate/callback; malformedP+D and ordinary probes correct; immediate paired recoveries yield38; warm phrase positive positional work proven.
- [ ] Q07 full25calls, real normless unrelated corrupt-list triple, exact injected errors, unchanged Lexical/Typed/select_keys/defaultLegacy contracts and work.
- [ ] B01 all five slots/full f32/fields/aggregation, independent F/R/retention, invalid private slot release, isolated no-score work; four public batches and three private calls.
- [ ] B02 exactly11 calls, originalPIT retained, saved first NoScores token for same-demand stalePIT, complete page/public/internal token data.
- [ ] I01 fixedpages/literalg2/g3/g4/complete73hits15tokens/actualcompact/noop/checkedcleanup; RF01 complete39success27hits5tokens/providerpairs and fullLegacy/CountOnlyoracles.
- [ ] All final focused/regression/real-service/QA01–QA18/probe-msrv/parser commands genuinely passed on recordedF2_TESTED; Lines≥85% inbothmodes, branches reported honestly.
- [ ] F1 correction record covers all overstated/incomplete claims; per-case worksheet and actual raw summaries agree; no fabricated historic parser receipt.
- [ ] F2_TESTED→H_F2 docs-only; evidence encoding/manifest and whole non-docs source proofs verify.
- [ ] ExistingPR138 updated/draft/open/unmerged; current-head CI truthfullyclassified; namedRF01/checkouts verified when available; terminal receipt/hash/cleanup accessible.

### 11.3 Ready-to-fill PR body

Replace bracketed values only from verified evidence; never publish a placeholder as an accomplished fact.

> PERF-07-D adds explicit Legacy, NoScores and CountOnly demand on the existing query paths. F1 repaired the real dictionary-boundary witness, several assertions and the selected-probe lock, but its own blocked status and independent review identified incomplete acceptance work.
>
> F2 completes the remaining tests within the existing inventory: correct corruption-owner and live-mask setup; exact work/resource/refusal/sibling checks; complete result/cursor/batch and real-boundary oracles; actual row counts and retained measurements. It explicitly corrects the earlier native-C oracle to 12 decodes, 12 intersections and 0 scans. Production code, the verified S01 repair and canonical lock remain unchanged.
>
> Source: F2_BASE [fullSHA/tree], F2_TESTED [fullSHA/tree], H_F2 [fullSHA/tree], with docs-only successor proof. Local status [actual]; D/B/C [actualcounts], FsDirectory [actualnamedtotals], pinnedRustFS [actualnamedtotals/providerpairs], QA01–QA18/probe-msrv [actual], Lines [actualdefault/all-features], branches [actualmeasurementstatus]. Evidence and F1 corrections: [links].
>
> Current-head hosted run [id], actual checkout [SHA/relationship], job results [actual], namedRF01 [verified/pendingwithreason]. Terminal package [accessiblelink] and receiptSHA-256 [digest]. Delivery [actual]. Draft and unmerged; independent review pending. No timing/speedup claim; subsequent PERF-07 work and standalone remote mutation-free compaction publication remain separate.

### 11.4 Critical agent rules

Execute the finite remaining design continuously. Preserve verified repairs and historical evidence. Build the prescribed real fixture before measuring it. Reset before arming; capture before recovery. Assert literal results independently, count actual calls, and retain actual values. Do not confuse a passing body with complete subrow acceptance or a delivered draft with an accepted PR. A new design question stops affected work; a routine authorized step does not. Finish all independent authorized work and report exact immutable source, evidence, unresolved gates and delivery status.

## Appendix A. Stable test inventory and source references

### A.1 Sixteen existing D library bodies

These names are fixed. Resolve their actual fully qualified module names from the compiled inventory and compare against F2_BASE; do not count D-prefixed helpers as tests.

```text
perf07d_a01_demand_validation_matrix
perf07d_a02_batch_demand_defaults_and_validation
perf07d_a03_demand_fingerprint_binding
perf07d_s01_live_summary_and_strict_cardinality
perf07d_r01_no_score_omits_bm25_preparation
perf07d_x01_unscored_shape_validation_and_ledger
perf07d_q01_query_demand_differential_matrix
perf07d_q02_strict_routes_masks_and_refusals
perf07d_q03_sort_projection_and_cursor_matrix
perf07d_q04_count_only_and_aggregation
perf07d_q05_limits_cancellation_and_recovery
perf07d_q06_corruption_and_error_precedence
perf07d_q07_legacy_norms_and_sibling_contracts
perf07d_q08_empty_singleton_and_concurrent_owners
perf07d_b01_mixed_demands_and_slot_memory
perf07d_b02_pinned_cursor_demand_and_budget
```

Real named D bodies remain `perf07d_i01_real_fs_demand_mutations_pit_compaction` and `perf07d_rf01_real_rustfs_demand_cold_and_pit` in their existing integration targets. No new test bodies are needed.

### A.2 Immutable reviewed sources

All links below identify the reviewed F2_BASE, rather than a moving branch. Line anchors aid inspection; the named symbol and fixed commit govern the contract.

- [Authoring guide](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/docs/DETAILED_PR_PLAN_AUTHORING_GUIDE.md), especially in-progress reconciliation, correctness/evidence discipline, continuous execution and exception matrix.
- [F1 execution contract](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/docs/pr-artifacts/perf-07-d-f1/PERF07D_F1_DETAILED_FIX_PLAN.md).
- [X01 local shadow and late-corruption setup](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/execute.rs#L4153).
- [Q01 existing differential body](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/unified.rs#L13308).
- [Q03 literal helper](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/unified.rs#L13877).
- [Q05 incomplete fixture/body](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/unified.rs#L14411).
- [Q06 wrong cap-owner binding and discarded counts](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/unified.rs#L14740).
- [Q07 current topology/sibling body](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/unified.rs#L14808).
- [B01 current slot verification](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/batch.rs#L750) and [B02 redundant request](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/search/batch.rs#L1012).
- [I01 adaptive page walk](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/tests/perf06_c2_physical.rs#L3404) and [discarded compact outcomes](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/tests/perf06_c2_physical.rs#L3795).
- [RF01 CountOnly/Legacy oracle gaps](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/tests/pr15g_b_rustfs.rs#L1350).
- [Native masks are present even when all true](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/index/visibility.rs#L124) and [effective live intersection](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/crates/quervant-core/src/index/snapshot.rs#L759).
- [F1 measured-values claims](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/docs/pr-artifacts/perf-07-d-f1/evidence/measured-values.md), [worksheet](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/docs/pr-artifacts/perf-07-d-f1/evidence/correctness-worksheet.md), and [decision register](https://github.com/yduchesne/quervant/blob/3a94d6abef12e1e1976d7b22521cf9cd39dd538b/docs/pr-artifacts/perf-07-d-f1/evidence/decision-register.md).
- [Reviewed current-head workflow run](https://github.com/yduchesne/quervant/actions/runs/46484183306) and [completed named RustFS job](https://github.com/yduchesne/quervant/actions/runs/46484183306/job/142079191897).

End of fixed F2 execution contract.

