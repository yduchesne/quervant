# D03-F3 correctness and traceability

Status: **EXECUTED / PASS** at TESTED_F3 `86f1309…`. Every row below is backed by a
registered test that executed in the 278-test library run, or by an actually executed
real-etcd parent. No row is PASS-by-family.

## New F3 tests (11)

| Case | Test | Asserted behavior | Status |
|---|---|---|---|
| F3-R01 | `d03_f3_t01_telemetry_loss_outcomes` | Coordinator expiry → `leader_lost/lost`; refused election → `leader_lost/lost`; node expiry → `control_error/lost`; node `AmbiguousWrite` → `control_error/ambiguous`; node `LeaseUncertain` → `control_error/lost`; node never emits `leader_lost` | PASS |
| F2-R02 | `d03_f3_seam_strict_and_invocation` | Strict script exactness, no wildcard in strict mode, exact push/take consumption, invocation identity | PASS |
| F2-R02 | `d03_f3_seam_actions_and_connector_deadline` | `GrantThenTtl`, `TxnApplyThenPending`, connector 3s bound, drop witnesses | PASS |
| F2-U07 | `d03_f3_u07_lower_id_and_two_live_guards` | Lower-ID profile ordering; two-live E/V vectors | PASS |
| F2-U08 | `d03_f3_u08_bootstrap_elect_outcomes` | Bootstrap/Elect × Delegate, FalseAtR, ErrorAfterInvoke, ApplyThenError, ApplyThenAtDeadline | PASS |
| F2-U08 | `d03_f3_u08_remaining_command_outcomes` | Configure, Manage, Scheduler, Register, Report, SetMode, Resign, Leave × the same five outcomes | PASS |
| F2-U08 | `d03_f3_u08_extended_reply_matrix` | false R+1, false R−1, true R, true R−1, foreign/zero native, revision 0, invalid response, permission, late false at D, delegate at D−1ms | PASS |
| F2-U09 | `d03_f3_u09_guard_isolation_and_pinning` | Untouched pre-state replay; per-guard false M value/T value/S mod/L deleted/E mod/V mod; captured-M pinned snapshot across election; fresh revision; compaction → `SnapshotExpired` | PASS |
| F-U01 | `d03_f3_u01_run_actual_transient_paths` | Actual run continues on eight transients and stops once on fatal `WrongCluster` with no reconnect | PASS |
| F-U02 | `d03_f3_u02_endpoint_rotation_and_deadlines` | Bootstrap endpoint 0 only; next-op rotation; fatal no rotation; reader rotation; node TTL4/TTL30 | PASS |
| F-U07 | `d03_f3_u03_cancellation_matrix` | Pending Range/Grant/Renew cancellation with drop witnesses, no proof retained | PASS |
| F-U02 | `d03_f3_u02_all_kind_corruption` | T/S/L/E/V every truncation, extra byte, magic, length, reserved, version 2, 32769-byte frame | PASS |
| F-U17 | `d03_f3_u17_managed_inventory_cap` | 16 accepted, 17th `LimitExceeded`, no partial write | PASS |
| F-U10 | `d03_f3_u10_remaining_caps` | Manage at state cap; report sequence cap | PASS |

## Reconciled inherited rows

| Area | Registered test(s) | Status |
|---|---|---|
| Identity/profile/policy bounds | `d03_u01_identity_profile_policy_bounds` | PASS |
| Literal QCTL codec and corruption | `d03_u02_literal_codec_and_corruption`, `d03_f3_u02_all_kind_corruption` | PASS |
| Explicit bootstrap / D02 precondition | `d03_u03_explicit_control_bootstrap`, `d03_u03_bootstrap_requires_valid_d02`, `d03_u21_bootstrap_pending_budget` | PASS |
| Election/standby/ambiguous | `d03_u04_exact_election_and_standby`, `d03_u06_leader_lease_and_ambiguous_election` | PASS |
| Stale fencing/term cap | `d03_u05_stale_leader_fence_and_term_exhaustion` | PASS |
| Resign/cancellation | `d03_u07_resign_and_cancellation`, `d03_f3_u03_cancellation_matrix` | PASS |
| Desired fence full compare set | `d03_u08_desired_fence_full_compare_set` | PASS |
| Registration/epoch/live lease | `d03_u09_registration_epoch_and_live_lease` | PASS |
| Report phase matrix | `d03_u10_report_phase_matrix`, `d03_u11_report_phase_matrix`, `d03_u12_corrupt_live_record_fails_closed` | PASS |
| Pinned snapshot / no latest fallback | `d03_u13_pinned_snapshot_no_latest_fallback` | PASS |
| Range admission / record relationships | `d03_u14_range_response_admission`, `d03_u15_control_record_relationships`, `d03_u15_state_structure_relationships` | PASS |
| Admin CAS / orphan keys | `d03_u16_configuration_and_admin_cas`, `d03_u16_orphan_node_keys_fail_closed` | PASS |
| Manage bounds/identity/deleted | `d03_u17_manage_bounds_and_catalog_identity`, `d03_u17_manage_deleted_and_missing`, `d03_f3_u17_managed_inventory_cap` | PASS |
| Scheduler finite oracle and constraints | `d03_u19_candidate_role_format_and_domain`, `d03_u20_resource_and_domain_constraints`, `d03_u22_deterministic_candidate_ties`, `d03_u23_finite_small_scheduler_oracle`, `d03_u24_priority_and_stickiness`, `d03_u25_activate_before_drain`, `d03_u26_drain_cancellation_and_writer_intent`, `d03_u27_membership_and_stale_observations` | PASS |
| Schema reset / catalog reconciliation | `d03_u18_catalog_schema_reset_reconciliation`, `d03_u35_bridge_uses_real_d02_validation` | PASS |
| Budgets and renewal proof | `d03_u28_strict_deadline_helper`, `d03_u29_session_local_budget_and_renewal`, `d03_u30_split_conflict_and_ambiguous_are_not_retried`, `d03_f3_u01_run_actual_transient_paths` | PASS |
| Endpoint provenance/stickiness | `d03_u31_sticky_endpoint_selection`, `d03_u33_endpoint_and_error_provenance`, `d03_f3_u02_endpoint_rotation_and_deadlines` | PASS |
| Pending future ownership | `d03_u32_pending_future_ownership`, `d03_f3_u03_cancellation_matrix` | PASS |
| ControlTxn bounds/key policy | `d03_u34_control_txn_bounds_and_key_policy` | PASS |
| F1 run/connect/budget/renewal/conflict/publication/cancel | `d03_f1_u01..u14` | PASS |
| F2 renewed bound, range/codec, unobserved drain, guards, caps, literal vectors, outcome matrix | `d03_f2_u01`, `d03_f2_u05` (×2), `d03_f2_u06`, `d03_f2_u07`, `d03_f2_u08`, `d03_f2_u09`, `d03_f2_u10` | PASS |
| Trace redaction/outcomes | `d03_trace_redaction_and_outcomes` | PASS |

## Real parents

| Case | Test | Raw/typed proof | Status |
|---|---|---|---|
| R01 | `d03_r01_atomic_bootstrap_and_leader_election` | Exact control-image deltas for bootstrap, election, idle, resign, reacquire; D02 image unchanged | PASS |
| R02 | `d03_r02_deterministic_placement_reports_and_drain` | No-op image equality; report scope exactly two live records; deterministic placement/drain | PASS |
| R03 | `d03_r03_client_partition_and_automatic_coordinator_failover` | Owned run `!is_finished` → bounded `Ok(())`; typed partition; state unchanged by refused stale CAS | PASS |
| R04 | `d03_r04_real_raft_member_failure_quorum_loss_and_recovery` | Catalog image equal; state/term equal across quorum loss; actual Range no-quorum proof | PASS |
| R05 | `d03_r05_node_incarnation_schema_and_tombstone_reconcile` | Registration scope exactly epoch+live; refused stale report no write; inc2/rev2; schema/tombstone preserved | PASS |
| R06 | `d03_r06_scoped_mtls_rbac_and_wrong_cluster` | Denial groups leave the full `/quervant/v1/` image unchanged; attached lease denial; same-incarnation report after resign | PASS |

## Execution counts

- Library: 278 registered, 278 executed, 0 failed, 0 ignored.
- D03 real: 6 registered/executed ignored, 0 failed; 20 READY/20 REAP.
- D02 real: 10 registered/executed ignored, 0 failed; 25 READY/REAP.
- QA: 108 executed, 108 passed.
- Coverage: `quervant-distributed` 13299/14161 lines = 93.9129%.

## Not proven

No publication pointer, physical shard start/stop, query/data-plane readiness, exhaustive
partition/DR, performance claim, or D04 roadmap completion is asserted.
