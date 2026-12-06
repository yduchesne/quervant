# D03 test traceability

All tests are deterministic. Unit tests drive the real store/driver over an
independent in-memory MVCC+lease model with an independently built QCAT catalog
fixture; the model's `Kv::txn` panics to prove the D02 write path is never used
through the read-only bridge. Real tests use a genuine authenticated three-member
etcd v3.6.17 cluster.

## Unit families (`crates/quervant-distributed/src/control/tests.rs`)

| Family | Test symbol(s) | Primary invariants |
|---|---|---|
| U01 | `d03_u01_identity_profile_policy_bounds` | I06 bounded identities, profile/policy validation, no clamping |
| U02 | `d03_u02_literal_codec_and_corruption` | Exact Appendix-A `QCTL` literals, truncation/format/checksum/identity corruption |
| U03 | `d03_u03_explicit_control_bootstrap`, `d03_u03_bootstrap_requires_valid_d02` | I01 explicit atomic bootstrap, no auto-init, missing D02 |
| U04 | `d03_u04_exact_election_and_standby` | I02 exact election txn, one lease, standby |
| U05 | `d03_u05_stale_leader_fence_and_term_exhaustion` | I02 stale term/lease refusal, no mutation |
| U06 | `d03_u06_leader_lease_and_ambiguous_election` | I02/I08 verified lease replies, applied-then-lost ambiguity, no adoption |
| U07 | `d03_u07_resign_and_cancellation` | I07/I08 resign deletes only leader, cancellation drops the pending proof once |
| U08 | `d03_u08_desired_fence_full_compare_set` | I02/I04 exact ordered guard set; every mutated guard fails the prepared txn; no state write |
| U09 | `d03_u09_registration_epoch_and_live_lease` | I03 epoch/live atomic registration, monotone incarnation |
| U10 | `d03_u10_report_phase_matrix` | I03/I07 report phase table and no-op behaviour |
| U11 | `d03_u11_report_phase_matrix` | Full report phase matrix: absent/opening/ready/regression/stale token |
| U12 | `d03_u12_corrupt_live_record_fails_closed` | I02 corrupt persisted records fail closed |
| U13 | `d03_u13_pinned_snapshot_no_latest_fallback` | I04 pinned snapshot, external post-anchor write invisible, compaction typed |
| U14 | `d03_u14_range_response_admission` | I04 range/header admission, D02 leased meta refused |
| U15 | `d03_u15_control_record_relationships`, `d03_u15_state_structure_relationships` | I02/I04/I06 MVCC relationships and structural state validation |
| U16 | `d03_u16_configuration_and_admin_cas`, `d03_u16_orphan_node_keys_fail_closed` | I06 bounded inventory, immutable profiles, separate modes, orphan keys |
| U17 | `d03_u17_manage_bounds_and_catalog_identity`, `d03_u17_manage_deleted_and_missing` | I05/I06 1024-shard rejection, 128 total bound, tombstone/nonexistent handling |
| U18 | `d03_u18_catalog_schema_reset_reconciliation` | I05 schema invalidation, whole-index reset, cleared placements |
| U19 | `d03_u19_candidate_role_format_and_domain` | I06 role/format/domain/draining eligibility, no relaxation, writer colocation |
| U20 | `d03_u20_resource_and_domain_constraints` | I06 anti-affinity and no overbooking |
| U21 | `d03_u21_bootstrap_pending_budget` | I06 cluster and per-node bootstrap budgets |
| U22 | `d03_u22_deterministic_candidate_ties` | I06 deterministic order and used-slot tie-break |
| U23 | `d03_u23_finite_small_scheduler_oracle` | I06 768-case independent candidate oracle (domains × liveness × roles × capacity × existing reader) |
| U24 | `d03_u24_priority_and_stickiness` | I07 priority order and no gratuitous movement |
| U25 | `d03_u25_activate_before_drain` | I07 spare before drain; old reader retained |
| U26 | `d03_u26_drain_cancellation_and_writer_intent` | I07 replacement cancellation, writer replace/remove intent |
| U27 | `d03_u27_membership_and_stale_observations` | I03/I07 diagnostics are observational; stale incarnation not corruption |
| U28 | `d03_u28_strict_deadline_helper` | I08 strict pre/post deadline semantics |
| U29 | `d03_u29_session_local_budget_and_renewal` | I08 local valid-until, verified renewal, no re-adoption |
| U30 | `d03_u30_split_conflict_and_ambiguous_are_not_retried` | I02/I08 stale CAS refused, state unchanged, no blind retry |
| U31 | `d03_u31_sticky_endpoint_selection` | I09 sticky endpoint per operation |
| U32 | `d03_u32_pending_future_ownership` | I08 pending future dropped exactly once, no detached work, conservative ambiguity |
| U33 | `d03_u33_endpoint_and_error_provenance` | I09 endpoint/error sanitization |
| U34 | `d03_u34_control_txn_bounds_and_key_policy` | I02 bounded txns, leased/durable key policy |
| U35 | `d03_u35_bridge_uses_real_d02_validation` | I04/I05 real D02 validation through the bridge, fail closed on corrupt meta |
| Trace | `d03_trace_redaction_and_outcomes` | Structured `tracing` target/fields, committed-only events, no secret content, no committed event on ambiguity/no-op |

Result: `cargo test -p quervant-distributed --lib` reports **242 passed**
(202 preserved D02/D01 library tests + 40 D03 control tests).

## Real parents (`crates/quervant-distributed/tests/control_etcd.rs`)

| ID | Test | Coverage |
|---|---|---|
| R01 | `d03_r01_atomic_bootstrap_and_leader_election` | Concurrent explicit bootstrap, atomic T0/S0, concurrent election, stable renew, resign, successor term, stale admin rejection, unchanged catalog |
| R02 | `d03_r02_deterministic_placement_reports_and_drain` | Profile/manage no-ops, P0/P1/P2 placement, Bootstrapping→Ready, draining spare before drain |
| R03 | `d03_r03_client_partition_and_automatic_coordinator_failover` | Owned client-path relay partition, local proof loss, automatic successor term, stale raw CAS refused, unchanged desired state |
| R04 | `d03_r04_real_raft_member_failure_quorum_loss_and_recovery` | Actual Raft leader death, reacquisition, quorum loss, no-quorum typed failure, two genuine restarts, durable state/term/catalog preserved, recovery mutation |
| R05 | `d03_r05_node_incarnation_schema_and_tombstone_reconcile` | Lease expiry/assignment removal, incarnation 2, stale token rejection, fresh token, rename invariant, schema reset, tombstone removal, recreated id |
| R06 | `d03_r06_scoped_mtls_rbac_and_wrong_cluster` | Real scoped RBAC denials, outsider denial, wrong native, five TLS negatives, unchanged inventory, observer election denial, valid successor and report |

## QA (`tests/qa/test_workflow.py::D03RealRunnerValidationTests`)

QA01 valid roster and alternate R04 restart ordinals; QA02 parent roster/summary
negatives; QA03 member identity negatives; QA04 restart/reap ordering; QA05
runner requires both suites after D02 validation with `pipefail` and no skip;
QA06 validator exit/main-guard and workspace exclusion. The full QA discovery
reports **108 passed** (102 preserved + 6 D03).
