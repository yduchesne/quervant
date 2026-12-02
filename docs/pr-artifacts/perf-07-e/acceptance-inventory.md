# PERF-07-E acceptance inventory

**Current disposition: `PERF07_E_REVIEW_FIXES_VERIFICATION_PENDING`.**
This inventory describes the strengthened review source. All 27 library bodies
and all three real-boundary bodies exist. Source presence, focused execution,
and terminal acceptance are recorded separately. Old checkpoint counters and
absent-body statements have been removed from the current-state tables.

## 1. Source and historical evidence

| Identity | Value / scope |
| --- | --- |
| `BASE_E` / current inspected main | `d9982633058e30f7a9e8be0a4432e6fb408f69cf`, tree `804de447759adac0350ac763564e8564104cbe96` |
| Reviewed delivered head | `e19d53e65f541e7b977fbba0dc9600d0d178e971` |
| Previous `TESTED_E` | `6773eb583d1a8d74ef7a58d50775520f301a27d6`, tree `b92f903cb090dc6245bacacb68f0686118d000bc` |
| Historical source qualification | Reported T01–T07 and QA01–QA19 passed on previous `TESTED_E`; independent review subsequently found missing oracles/topologies. |
| Historical coverage | 94.50% default / 94.23% all-features; historical source only. |
| Current review correction source | The source commit is recorded in the F1 review report and verification handoff. A new `TESTED_F1` is reserved for the coding agent's frozen qualification candidate. |

The old green runs are preserved as provenance in `PERF07E_EXECUTION_REPORT.md`.
They do not close current-source terminal gates. The review did not establish a
new production-engine defect; corrections are in tests and status records. The
writer snapshot visibility change is confined to existing `#[cfg(test)]` items.

## 2. Library inventory — 27 bodies

Every row is **PRESENT**, source-reviewed, and **PASS in the focused Rust 1.85.0
reviewer run**. Full corrected-source acceptance remains pending. The command
selected exactly 27 library tests, with 27 passed, zero failed and zero ignored.

| ID | Exact body | Current distinguishing assertions |
| --- | --- | --- |
| A01 | `perf07e_a01_field_detail_schema_contract` | Schema detail types, defaults, rejection precedence and equality. |
| A02 | `perf07e_a02_compiled_capability_requirements` | Compiled leaf requirements, Boolean polarity and declaration-based capability checks. |
| A03 | `perf07e_a03_cursor_detail_fingerprint` | Frozen default fingerprint and detail/demand identity separation. |
| F01 | `perf07e_f01_schema_versions_and_default_bytes` | Canonical v1/v2 descriptors and byte-identical pre-E default witnesses. |
| F02 | `perf07e_f02_literal_docs_and_frequency_bytes` | Independent Docs and frequency byte literals, full DF values and EOF. |
| F03 | `perf07e_f03_docs_framing_boundaries` | Framing sizes, counts, restart order and encoder boundaries. |
| F04 | `perf07e_f04_docs_corruption_and_terminal_validation` | Paired-fault precedence, real public cursor errors and terminal latching. |
| F05 | `perf07e_f05_reader_capabilities_and_cursor_states` | Reader capabilities, real-entry extents, cancellation/resumption and stale-current prevention. |
| F06 | `perf07e_f06_segment_detail_metadata_admission` | Feature/schema/norm/marker negotiation, healthy controls and no-term admission. |
| F07 | `perf07e_f07_manifest_feature_correspondence` | Manifest outer/embedded/reference capability correspondence. |
| F08 | `perf07e_f08_detail_limits_certificates_and_owners` | Independent owner histories, exact B/E/occurrence observations, admitted-budget baseline and last-owner release. |
| W01 | `perf07e_w01_writer_omission_norms_and_values` | True frequencies including returned Positions Posting.freq, complete values, norms and literal Docs payloads. |
| Q01 | `perf07e_q01_request_operator_detail_matrix` | Complete operator/detail/demand, phrase, absent, empty, real zero-analysis and deleted-state matrix; full responses and zero scoring. |
| Q02 | `perf07e_q02_boolean_polarity_and_typed_siblings` | Boolean polarity, real inclusive Range child, complete typed/lexical siblings and actual blue2/red1 Keyword grouping. |
| Q03 | `perf07e_q03_validation_precedence_before_io` | Exact cold validation precedence, finite capability rows, real empty/Keyword controls, same-owner recovery and cursor rejection invariance. |
| Q04 | `perf07e_q04_docs_executor_limits_cancel_and_corruption` | Real generic/count U execution, exact work/candidate/scanned boundaries, cleanup on all returns, isolated alpha corruption and finite cancellation recovery. |
| Q05 | `perf07e_q05_query_mutation_selection` | Complete writer atomicity, literal revision/value outcomes, refresh/commit/reopen/held-view preservation and exact idempotent replay. |
| Q06 | `perf07e_q06_batch_detail_errors_and_aggregation` | Complete six-slot payloads and typed errors; real retained-memory ownership and fixed byte arithmetic. |
| Q07 | `perf07e_q07_detail_pagination_and_binding` | Full page fields/tokens/metadata, demand/detail mismatch, real new-PIT rejection and original-PIT recovery. |
| Q08 | `perf07e_q08_lexical_api_and_route_preservation` | Direct lexical membership/errors and exact deferred versus zero-score route observations. |
| M01 | `perf07e_m01_compact_detail_and_norms` | All-mode norms, memberships/frequencies/full positions and independent scores; both source objects reread unchanged from Directory. |
| M02 | `perf07e_m02_compact_without_stored_lexical_values` | Indexed-only compaction, complete Source responses, all-mode norms and capability siblings. |
| M03 | `perf07e_m03_compaction_cancel_and_retry` | Three cancellation stages, immutable visibility, complete postings/phrase/Source retry and held-PIT preservation. |
| M04 | `perf07e_m04_existing_index_detail_change_rejected` | Six detail transitions and genuine frozen historical bytes; exact rejection, all-object immutability and recovery. |
| M05 | `perf07e_m05_committed_segment_schema_and_feature_mismatch` | Digest-valid committed feature/schema mismatch with exact rejection and healthy recovery. |
| M06 | `perf07e_m06_empty_deleted_and_noop_generations` | Original and partial-deletion schedules, actual persisted manifest/reference correspondence, raw representation, no-op and held-PIT checks. |
| P01 | `perf07e_p01_patch_reconstruction_preserves_detail` | Effective-live stored winner plus true post-flush/precommit reconstruction refusal, exact revisions/atomicity and committed/reopened views. |

No additional registered test was introduced. M06 is still one registration.
The finite Q03, Q04, lifecycle and replay subrows remain inside their original
bodies and are not replaced by a registration-count assertion.

## 3. Real boundaries — three bodies

| ID | Exact body | Current source and focused evidence | Terminal acceptance |
| --- | --- | --- | --- |
| I01 | `perf07e_i01_real_fs_postings_detail_lifecycle` | PRESENT; real FsDirectory, persisted g1/g2 manifests and segment bytes, same-PIT full replay, cleanup. Rust 1.85.0 focused PASS: 30 successes / 26 hit checks / 3 cursors / 12 capability errors / 1 stale-PIT error. | PENDING T03 |
| I02 | `perf07e_i02_legacy_mixed_default_capabilities_compact` | PRESENT; original frozen fixture, complete projections, 2 normless + 1 normed g2 segments, real compacted reopen and full held-PIT replay. Rust 1.85.0 focused PASS: 21 requests / 87 hit checks / 0 cursors. | PENDING T04 |
| RF01 | `perf07e_rf01_real_rustfs_postings_detail_lifecycle` | PRESENT; exactly four workspaces, g2 first opened after remote publication, full response/token replay and explicit cleanup. Actual pinned-service execution is assigned to the coding agent. | PENDING focused RF01 and T05 |

The shared V helper retains all seven g1 / six effective-g2 successful responses,
including both CountOnly responses, and checks each response's generation, view
and permitted cursor/aggregation shape. RF01 must still observe provider pairs
1→1, 2→2, 1→1 and the same 30/26/3/12/1 counters as I01.

## 4. Current reviewer checks versus terminal gates

Reviewer checks are incremental. They are not the comprehensive qualification.
The actual commands, source identity and captured output are recorded in the F1
review report; no unexecuted RustFS run, coverage or CI pass is inferred.

| Gate | Current corrected-source state |
| --- | --- |
| Changed-file Rust 1.85.0 formatting and parse | PASS, ten changed Rust files |
| Focused E library + I01 + I02 | PASS on Rust 1.85.0, 27 + 1 + 1 selected/passed |
| Focused Q04 cancellation | Measured `P = 14` in that reviewer run; every ordinal 1…P and immediate healthy recovery passed. P is measured afresh by the test. |
| T01/T02 serial/parallel 27-body library qualification on 1.98.1 | NOT RUN for current source |
| T03/T04 real local/legacy qualification on 1.98.1 | NOT RUN for current source |
| T05 six real RustFS bodies, including RF01 | NOT RUN for current source |
| T06 real-service B1 body | NOT RUN for current source |
| T07 seven real-proxy bodies | NOT RUN for current source |
| QA01–QA19 | NOT RUN as a current-source terminal matrix |
| Workspace coverage, default and all-features | NOT MEASURED for current source; both must meet 85% |
| Hosted CI | A fresh corrected-source result must be observed; old-source success is historical. |

## 5. Readiness and completion

The coding agent first pulls the existing branch, audits the fixed assertions,
runs the prescribed focused checks and real RF01, and applies necessary small
fixes under the verification plan's decision matrix. It then commits a clean
`TESTED_F1` and admits local and remote terminal groups independently once their
prerequisites hold. A remote dependency failure does not block independent local
verification. A source/test/configuration change after freezing invalidates all
affected mandatory qualification; documentation-only result records may follow
a qualified source if they do not change any execution input.

Implementation remains separate from acceptance. Mark terminal gates PASS only
with their current-source command, selected/passed counts, topology and output.
Keep PR #140 draft and unmerged and preserve independent review as an open gate
until the evidence is assessed. No PERF-07-F–I work or timing campaign is part of
this amendment.

## 8. F1 verification status (2026-12-01)

`FIX_E_F1` = `ca04b2d5f5348f2ce99f66cefcecac04bae35d03` (tree
`7251fed9f48ee8792318458adad335065bd3f877`) was pulled fast-forward and verified
unchanged; it is also `TESTED_F1`. No verification fix was necessary.

| Gate group | Result on `TESTED_F1` |
| --- | --- |
| V01–V13 source audit | Complete; every row cites its body in `PERF07E_F1_VERIFICATION_REPORT.md` §2 |
| Library registrations | Exactly the 27 prescribed fully-qualified names (diffed against Appendix A.3) |
| T01 / T02 | 27 passed / 27 passed |
| T03 / T04 | 1 passed (30/26/3/12/1) / 1 passed (21/87/0) |
| T05 / T06 / T07 | 6 / 1 / 7 passed, RF01 with the fixed counters and provider pairs |
| QA01–QA19 | All pass on 1.98.1 and 1.85.0, default and all-features |
| Coverage | Lines 94.50% default / 94.23% all-features (floor 85%) |
| Disposition | `PERF07_E_F1_VERIFIED_PENDING_INDEPENDENT_ACCEPTANCE` |

All earlier PASS rows in this document refer to the historical `TESTED_E`
(`6773eb5`) or to the pre-correction bodies; they are retained as historical
results and are not reused as current-source qualification. Independent
acceptance of PR #140 remains pending; the agent does not self-approve.
