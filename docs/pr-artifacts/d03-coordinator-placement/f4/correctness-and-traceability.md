# D03-F4 correctness and traceability

Status: **EXECUTED / PASS** at TESTED_F4 `60b6904182c2197134e8ccf72aa0643a983c4feb`. Every row names the actual assertion test; no family-only PASS is used.

## Restored regressions

| ID | Test | Assertion | Status |
|---|---|---|---|
| RESTORE-U02 | `d03_f2_u02_all_deadline_boundaries` | +2s success, +3s/+4s Deadline; no-op/expiry boundaries | EXECUTED-PASS |
| RESTORE-U03 | `d03_f2_u03_owned_cancellation_and_trace` | owned cancellation, drop witness, trace | EXECUTED-PASS |
| RESTORE-U04 | `d03_f2_u04_record_context_and_pruning` | two-index pruning, no-op retention, reset, other-index preservation | EXECUTED-PASS |

## Command outcomes (50)

| ID | Oracle | Status |
|---|---|---|
| CMD-Bootstrap-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Bootstrap-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Bootstrap-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Bootstrap-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Bootstrap-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Elect-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Elect-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Elect-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Elect-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Elect-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Configure-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Configure-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Configure-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Configure-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Configure-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Manage-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Manage-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Manage-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Manage-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Manage-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Scheduler-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Scheduler-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Scheduler-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Scheduler-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Scheduler-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Register-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Register-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Register-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Register-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Register-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Report-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Report-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Report-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Report-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Report-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-SetMode-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-SetMode-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-SetMode-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-SetMode-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-SetMode-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Resign-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Resign-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Resign-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Resign-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Resign-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Leave-Delegate | `d03_f4_cmd_literal_specs` exact literal guards/writes + `d03_f3_u08_*` actual | EXECUTED-PASS |
| CMD-Leave-FalseAtR | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Leave-ErrorAfterInvoke | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Leave-ApplyThenError | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |
| CMD-Leave-ApplyThenAtDeadline | `d03_f3_u08_*`: identical submitted spec to Delegate and exact applied/pre image | EXECUTED-PASS |

## Reply outcomes (36)

| ID | Test | Status |
|---|---|---|
| REPLY-SetMode-FalseAtRPlus1 | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-FalseAtRMinus1 | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-TrueAtR | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-TrueAtRMinus1 | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-ForeignNative | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-ZeroNative | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-ZeroRevision | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-InvalidResponse | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-PermissionDenied | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-DeadlineAfterInvoke | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-LateFalseAtDeadline | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-SetMode-DelegateAtDMinus1 | `d03_f3_u08_extended_reply_matrix` | EXECUTED-PASS |
| REPLY-Elect-FalseAtRPlus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-FalseAtRMinus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-TrueAtR | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-TrueAtRMinus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-ForeignNative | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-ZeroNative | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-ZeroRevision | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-InvalidResponse | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-PermissionDenied | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-DeadlineAfterInvoke | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-LateFalseAtDeadline | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Elect-DelegateAtDMinus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-FalseAtRPlus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-FalseAtRMinus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-TrueAtR | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-TrueAtRMinus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-ForeignNative | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-ZeroNative | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-ZeroRevision | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-InvalidResponse | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-PermissionDenied | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-DeadlineAfterInvoke | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-LateFalseAtDeadline | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |
| REPLY-Report-DelegateAtDMinus1 | `d03_f4_reply_matrix_elect_and_report` | EXECUTED-PASS |

## Guard, pin, run, trace and record rows

| ID | Test | Status |
|---|---|---|
| RACE-positive-replay | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| RACE-M-mod/value | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| RACE-T-mod/value | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| RACE-S-mod/value | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| RACE-L-removed | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| RACE-E1-mod | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| RACE-V1-mod | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| RACE-E2/V2-absent | `d03_f3_u09_guard_isolation_and_pinning` | EXECUTED-PASS |
| PIN-managed-state | `d03_f3_u09_guard_isolation_and_pinning (state_rev2 pinned, fresh 3)` | EXECUTED-PASS |
| PIN-compaction | `d03_f3_u09_guard_isolation_and_pinning (SnapshotExpired)` | EXECUTED-PASS |
| RUN-eight-transients | `d03_f3_u01_run_actual_transient_paths (Deadline observed at +11s)` | EXECUTED-PASS |
| RUN-fatal-variants | `d03_f4_run_fatal_variants` | EXECUTED-PASS |
| RUN-endpoints/TTL4/TTL30 | `d03_f3_u02_endpoint_rotation_and_deadlines` | EXECUTED-PASS |
| RUN-cancellation | `d03_f3_u03_cancellation_matrix` | EXECUTED-PASS |
| TRACE-committed-fields | `d03_trace_redaction_and_outcomes (exact state_rev/step_kind/node/inc)` | EXECUTED-PASS |
| TRACE-loss-outcomes | `d03_f3_t01_telemetry_loss_outcomes` | EXECUTED-PASS |
| CODEC-all-kind | `d03_f3_u02_all_kind_corruption` | EXECUTED-PASS |
| CODEC-record-context | `d03_f4_record_context_negatives` | EXECUTED-PASS |
| CODEC-body/relations | `d03_u02_literal_codec_and_corruption, d03_u15_control_record_relationships, d03_u15_state_structure_relationships` | EXECUTED-PASS |
| STORE-range/txn | `d03_u14_range_response_admission, d03_u34_control_txn_bounds_and_key_policy, d03_f2_u05_store_range_admission` | EXECUTED-PASS |
| REPORT-phases | `d03_u10_report_phase_matrix, d03_u11_report_phase_matrix, d03_f2_u06_unobserved_drain_release` | EXECUTED-PASS |
| CAPS-configure/setmode/manage/report | `d03_f3_u10_remaining_caps` | EXECUTED-PASS |
| CAPS-inventory | `d03_f3_u17_managed_inventory_cap, d03_u17_manage_bounds_and_catalog_identity` | EXECUTED-PASS |
| SCHEDULER-U19..U27 | `d03_u19_* through d03_u27_* (finite independent oracle)` | EXECUTED-PASS |
| BRIDGE-D02 | `d03_u35_bridge_uses_real_d02_validation, d03_u18_catalog_schema_reset_reconciliation` | EXECUTED-PASS |

## Real parents

| ID | Test | Proof | Status |
|---|---|---|---|
| R01-bootstrap | `d03_r01_atomic_bootstrap_and_leader_election` | exact winner/loser pair; T0/S0, T1/L1, resign delete L, T2/L2 raw deltas; term2 | EXECUTED-PASS |
| R02-configure/manage/register | `d03_r02_deterministic_placement_reports_and_drain` | literal S1-S5 deltas; exact E/V registration bodies and lease IDs | EXECUTED-PASS |
| R02-report/drain | `d03_r02_deterministic_placement_reports_and_drain` | Boot/Ready, wrong tuple, MarkDrain, release/removal, no-spare | EXECUTED-PASS |
| R03-held-relay | `d03_r03_client_partition_and_automatic_coordinator_failover` | held loopback stream + scoped view; original S preserved; typed partition; owned run join | EXECUTED-PASS |
| R04-leader-loss | `d03_r04_real_raft_member_failure_quorum_loss_and_recovery` | exact T2, survivor-only reader/coordinator failures, no-quorum Range, T3 recovery | EXECUTED-PASS |
| R05-incarnation | `d03_r05_node_incarnation_schema_and_tombstone_reconcile` | exact inc2 E/V delta; op1-op6 receipts; schema1/2 history; tombstone/recreate id2 | EXECUTED-PASS |
| R06-rbac/tls | `d03_r06_scoped_mtls_rbac_and_wrong_cluster` | renewed original handles; no re-registration; product wrong-CA/DNS/untrusted negatives; inc1 report after term2 | EXECUTED-PASS |

## Counts and residual boundaries

- Library: 285 registered/executed, 0 failed, 0 ignored.
- D03 real: 6/6, 20 READY+REAP; D02 real: 10/10, 25 READY+REAP; QA 108/108.
- Coverage: 13315/14161 = 94.0258%.
- No physical publication/activation/readiness, exhaustive partition/DR, performance or D04 claim.
- R05 expiry is covered by the exact unit lease/epoch test plus real absence/scope; R06 mismatched key uses the raw constructor negative because the product returns a fixed fail-closed `CorruptMetadata` (recorded in decisions).
