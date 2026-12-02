# PERF-07-E acceptance inventory

**Current disposition: `PERF07_E_F1_REVIEW_PASS_CI_PENDING`.**
The corrected source `TESTED_F1 = ca04b2d5f5348f2ce99f66cefcecac04bae35d03`
passed the full local qualification. Independent review of the unchanged source
and archived evidence passed; the remaining corrections concern reporting only.
All 27 library bodies and all three real-boundary bodies are qualified. CI for
the final reporting-only delivery is tracked separately, and PR #140 is unmerged.

## 1. Source and historical evidence

| Identity | Value / scope |
| --- | --- |
| `BASE_E` / current inspected main | `d9982633058e30f7a9e8be0a4432e6fb408f69cf`, tree `804de447759adac0350ac763564e8564104cbe96` |
| Reviewed delivered head | `e19d53e65f541e7b977fbba0dc9600d0d178e971` |
| Previous `TESTED_E` | `6773eb583d1a8d74ef7a58d50775520f301a27d6`, tree `b92f903cb090dc6245bacacb68f0686118d000bc` |
| Historical source qualification | Reported T01–T07 and QA01–QA19 passed on previous `TESTED_E`; independent review subsequently found missing oracles/topologies. |
| Historical coverage report | The earlier record reported 94.50% default / 94.23% all-features; these are historical reported figures, not current-source Lines measurements. |
| Current qualified source | `FIX_E_F1 = TESTED_F1 = ca04b2d5f5348f2ce99f66cefcecac04bae35d03`, tree `7251fed9f48ee8792318458adad335065bd3f877`; no source fix was needed during verification. |

The old green runs are preserved as provenance in `PERF07E_EXECUTION_REPORT.md`.
They do not close current-source terminal gates. The review did not establish a
new production-engine defect; corrections are in tests and status records. The
writer snapshot visibility change is confined to existing `#[cfg(test)]` items.

## 2. Library inventory — 27 bodies

Every row is **PRESENT**, independently source-reviewed, and **PASS** in the
reviewer's focused Rust 1.85.0 run and the coding agent's terminal Rust 1.98.1
serial/parallel runs. Each terminal invocation selected the exact 27 prescribed
registrations, with 27 passed, zero failed and zero ignored.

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
| I01 | `perf07e_i01_real_fs_postings_detail_lifecycle` | PRESENT; real FsDirectory, persisted g1/g2 manifests and segment bytes, same-PIT full replay, cleanup. Rust 1.85.0 focused PASS: 30 successes / 26 hit checks / 3 cursors / 12 capability errors / 1 stale-PIT error. | PASS T03: 1 selected/passed |
| I02 | `perf07e_i02_legacy_mixed_default_capabilities_compact` | PRESENT; original frozen fixture, complete projections, 2 normless + 1 normed g2 segments, real compacted reopen and full held-PIT replay. Rust 1.85.0 focused PASS: 21 requests / 87 hit checks / 0 cursors. | PASS T04: 1 selected/passed |
| RF01 | `perf07e_rf01_real_rustfs_postings_detail_lifecycle` | PRESENT; exactly four workspaces, g2 first opened after remote publication, full response/token replay and explicit cleanup. The pinned-service construction run passed. | PASS focused RF01; T05 selected/passed all six required bodies |

The shared V helper retains all seven g1 / six effective-g2 successful responses,
including both CountOnly responses, and checks each response's generation, view
and permitted cursor/aggregation shape. Both RF01 service sessions observed
provider pairs 1→1, 2→2, 1→1 and the same 30/26/3/12/1 counters as I01.

## 4. Current qualification evidence

The reviewer focused checks and the coding-agent terminal campaign are distinct
receipts on the same corrected source. Exact commands, input identities, exit
statuses and selected/passed totals are retained in
[PERF07E_F1_VERIFICATION_REPORT.md](PERF07E_F1_VERIFICATION_REPORT.md) and its
`f1-verification-evidence/f1-raw-logs.tar.gz` archive. Independent review checked
those receipts, including both real-service sessions and their cleanup proofs.

| Gate | Current corrected-source state |
| --- | --- |
| Changed-file Rust 1.85.0 formatting and parse | PASS, ten changed Rust files |
| Reviewer focused E library + I01 + I02 | PASS on Rust 1.85.0, 27 + 1 + 1 selected/passed |
| Reviewer focused Q04 cancellation | Measured `P = 14`; every ordinal and immediate healthy recovery passed. The test measures P afresh. |
| T01/T02 serial/parallel 27-body library qualification on 1.98.1 | PASS: 27/27 and 27/27, zero failed or ignored |
| T03/T04 real local/legacy qualification on 1.98.1 | PASS: one selected/passed each, with the prescribed complete counters |
| T05 six real RustFS bodies, including RF01 | PASS: six selected/passed, complete RF01 counters and provider pairs |
| T06 real-service B1 body | PASS: one selected/passed |
| T07 real-proxy bodies | PASS: seven selected/passed |
| QA01–QA19 | PASS on frozen `TESTED_F1`, with both specified toolchains and feature regimes |
| Workspace Lines, default and all-features | PASS: **94.19% / 93.84%**, both above the unchanged 85% floor |
| Independent source/evidence review | PASS; reporting corrections do not alter verification inputs or archived receipts |
| Hosted CI | Prior delivered source `e17941a0…` passed run `46797733790`; CI for the final reporting-only delivery is tracked separately and remains pending at this correction checkpoint. |

QA11/QA12 report Regions of 94.50% / 94.23%, Functions of 88.80% / 88.63%,
and Lines of 94.19% / 93.84%. Branch coverage was not measured. The first F1
summary transposed these column labels; F1-R1 corrects that prose from the
unchanged raw logs without replacing any measurement or rerunning a gate.

## 5. Completion and remaining delivery gate

The coding agent pulled `FIX_E_F1`, audited the assertions, passed its focused
checks and the real RF01 construction session, then qualified the same clean
committed source as `TESTED_F1`. No source repair or replacement qualification
candidate was necessary. The terminal logs and real-service teardown were
independently reviewed against the handoff plan.

The delivered heads through `408b551e514cd66c43f23cdef97568dd6f2e30a2` differ from
`TESTED_F1` only in documentation/evidence. The current review corrections update
reporting prose only; source, tests, frozen fixtures, configuration and archived
logs remain unchanged. Existing local qualification therefore remains valid.
Record the final delivered head and its CI result separately. PR #140 remains
unmerged; no new timing campaign or PERF-07-F–I work is included.

## 8. F1 verification and independent review (2026-12-01)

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
| Coverage | Lines 94.19% default / 93.84% all-features (floor 85%); Regions and Functions are separate metrics, and branches were not measured. |
| Disposition | `PERF07_E_F1_REVIEW_PASS_CI_PENDING`; source/evidence review passed, final reporting-delivery CI remains separate. |

The historical `TESTED_E` results are identified in §1 and the chronological
execution report. Reviewer-focused and coding-agent terminal PASS rows in this
inventory concern the corrected `TESTED_F1`, with separate receipts. Independent
review found no additional source fix necessary; F1-R1/F1-R2 correct metric
labels and contradictory status prose. Final reporting-delivery CI is the
remaining gate recorded by the current disposition.
