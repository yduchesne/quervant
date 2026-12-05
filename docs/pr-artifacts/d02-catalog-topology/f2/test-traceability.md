# D02-F2 test traceability (executed)

Every row below is backed by a source symbol with a non-vacuous assertion; the
coarse F1 rows were superseded by these exact subcases.

| Row | Symbol | Status |
|---|---|---|
| U01–U02 | `d02_u01_*`, `d02_u02_*` | PASS |
| U03–U05 | `d02_u03_routing_literal_table`, `d02_u04_*`, `d02_u05_*` | PASS |
| U06–U09 | `d02_u06_*`, `d02_u07_*`, `d02_u08_*`, `d02_u09_*`, `d02_f1_u08`, `d02_f1_u09` | PASS |
| U10–U11 | `d02_u10_literal_record_vectors`, `d02_u11_*`, `d02_f1_u10` | PASS |
| U12 | `d02_u12_*`, `d02_f1_u01`–`u06` | PASS |
| U13–U14 | `d02_u13_*`, `d02_u14_*`, `d02_f1_u11`, `d02_f1_u12` | PASS |
| U15 | `d02_u15_*` + literal 6-compare/5-write vector in `create_txn_literal` (F-U16/U15b) | PASS |
| U16 | `d02_u16_*` + `d02_f1_u15b_txn_response_integration` (stale-then-retry) | PASS |
| U17–U19 | `d02_u17_*`, `d02_u18_*`, `d02_u19_*` | PASS |
| U20–U22 | `d02_u20_*`, `d02_u21_*`, `d02_u22_*` | PASS |
| U23–U24 | `d02_u23_*`, `d02_u24_*`, `d02_f1_u12` | PASS |
| U25 | `d02_u25_*`, `d02_f1_u07` | PASS |
| U26 | `d02_u26_*`, `d02_f1_u15b` | PASS |
| U27 | `d02_u27_*`, `d02_f1_u13`, `d02_f1_u14` | PASS |
| U28 | `d02_u28_*`, `d02_f2_u03_*` | PASS |
| U29 | `d02_u29_*`, `d02_f1_u15b` | PASS |
| U30 | `d02_f1_u01` (TxnSpec bounds), `d02_f1_u16` (drop witness) | PASS |
| U31 | `d02_u31_*` + public `catalog_contract` | PASS |
| F-U01 | `d02_f1_u01_range_request_and_reply_bounds` | PASS |
| F-U02 | `d02_f1_u02_mvcc_metadata_validation` | PASS |
| F-U03 | `d02_f1_u03_unallocated_and_future_entry_rejected` | PASS |
| F-U04 | `d02_f1_u04_immutable_schema_and_receipt_versions` | PASS |
| F-U05 | `d02_f1_u05_conflicting_name_requires_valid_entry` | PASS |
| F-U06 | `d02_f1_u06_tombstone_reused_binding_and_receipt_relationships` | PASS |
| F-U07 | `d02_f1_u07_pagination_exact_boundaries_and_bad_lookahead` | PASS |
| F-U08 | `d02_f1_u08_persisted_schema_admission_parity` | PASS |
| F-U09 | `d02_f1_u09_schema_integrity_format_compatibility` | PASS |
| F-U10 | `d02_f1_u10_literal_record_error_discriminators` | PASS |
| F-U11 | `d02_f1_u11_open_bootstrap_revision_races` (5 scripted subcases) | PASS |
| F-U12 | `d02_f1_u12_view_and_meta_admission` | PASS |
| F-U13 | `d02_f1_u13_strict_deadline_helper_equality` (paused time, poll witness) | PASS |
| F-U14 | `d02_f1_u14_one_budget_across_catalog_calls` (incl. ready-at-equality) | PASS |
| F-U15 | `d02_f1_u15_txn_response_decision_table` + `d02_f1_u15b_txn_response_integration` | PASS |
| F-U16 | `d02_f1_u16_cancelled_pending_backend_call_is_owned` | PASS |
| N-U01a | `d02_f2_u01_live_name_binding_points_to_other_allocated_id` | PASS |
| N-U01b | `d02_f2_u01_tombstone_binding_context_is_not_bypassed` | PASS |
| N-U02 | `d02_f2_u02_record_bounds_digest_and_persisted_routing_errors` | PASS |
| N-U03 | `d02_f2_u03_endpoint_and_strict_publication_boundaries` | PASS |
| R01 | bootstrap/read-only/identity (1 child run) | PASS |
| R02 | lifecycle/routing/schema history/names (1) | PASS |
| R03 | concurrent create (1) | PASS |
| R04 | conflicting mutations/reservations (1) | PASS |
| R05 | receipt replay + same-op concurrency (2) | PASS |
| R06 | pages/compaction + 9 corruption fixtures (10) | PASS |
| R07 | mTLS/RBAC/negative TLS (1) | PASS |
| R08 | abrupt restart + replay (2 runs) | PASS |
| R09 | orphans + copied foreign state (4) | PASS |
| R10 | bounded outage + restart (2 runs) | PASS |
| QA01–QA10 | existing classifier/gate/workflow suite | PASS |
| F-QA01–F-QA06 | `D02RealRunnerValidationTests` (synthetic roster/installer negatives) | PASS |
