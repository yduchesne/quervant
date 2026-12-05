# D02 case traceability (actual execution)

| Case | Test symbol(s) | Topology | Status |
|---|---|---|---|
| U01 | `d02_u01_identity_parsing_and_order` | unit | PASS |
| U02 | `d02_u02_names_and_qualified_shards` | unit | PASS |
| U03 | `d02_u03_routing_literal_table` | unit | PASS |
| U04 | `d02_u04_routing_topology_bounds` | unit | PASS |
| U05 | `d02_u05_cross_index_identity_and_order` | unit | PASS |
| U06 | `d02_u06_canonical_descriptor_and_reversed_order` | unit | PASS |
| U07 | `d02_u07_schema_admission_rejections` | unit | PASS |
| U08 | `d02_u08_persisted_descriptor_corruption` | unit | PASS |
| U09 | `d02_u09_binding_fingerprint_mismatch_is_incompatible` | unit | PASS |
| U10 | `d02_u10_literal_record_vectors` | unit | PASS |
| U11 | `d02_u11_record_envelope_rejections` | unit | PASS |
| U12 | `d02_u12_metadata_relation_validation` | unit | PASS |
| U13 | `d02_u13_open_is_read_only` | unit | PASS |
| U14 | `d02_u14_bootstrap_refusals_and_ambiguity` | unit | PASS |
| U15 | `d02_u15_create_commits_all_records` | unit | PASS |
| U16 | `d02_u16_create_conflict_and_allocation_limits` | unit | PASS |
| U17 | `d02_u17_rename_transitions` | unit | PASS |
| U18 | `d02_u18_delete_lifecycle_is_metadata_only` | unit | PASS |
| U19 | `d02_u19_replace_schema_history` | unit | PASS |
| U20 | `d02_u20_receipt_replay_and_conflicts` | unit | PASS |
| U21 | `d02_u21_compare_false_is_atomic_conflict` | unit | PASS |
| U22 | `d02_u22_lost_ack_then_receipt_replay` | unit | PASS |
| U23 | `d02_u23_invalid_replies_and_pre_write_failures` | unit | PASS |
| U24 | `d02_u24_view_pinning_and_expiry` | unit | PASS |
| U25 | `d02_u25_paged_enumeration` | unit | PASS |
| U26 | `d02_u26_adapter_mapping_and_error_sanitization` | unit | PASS |
| U27 | `d02_u27_deadline_is_absolute_and_strict` | paused-time | PASS |
| U28 | `d02_u28_endpoint_validation_and_redaction` | unit | PASS |
| U29 | `d02_u29_public_error_display_has_no_payload` | unit | PASS |
| U30 | folded into U15/U16/U21/U26 (bounded Txn shape, no retry) | unit | PASS |
| U31 | `d02_u31_reserved_selection_seam` + contract | unit/contract | PASS |
| R01–R10 | `d02_r01…d02_r10` | **real etcd 3.6.17, mTLS+RBAC** | PASS (10/10) |
| QA01–QA10 | `D02AdmissionTests`, `test_qa04…qa08`, roster/guard assertions | python | PASS |
| U01–U09/U31 surface | `tests/catalog_contract.rs` (6 tests) | public API | PASS |

Ordinary `catalog_etcd` selection shows `0 passed; 0 failed; 10 ignored`; the explicit
real run shows `10 passed; 0 failed; 0 ignored`.
