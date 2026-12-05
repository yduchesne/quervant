# D02-F1 test traceability (executed)

| Case | Symbol | Status |
|---|---|---|
| F-U01 | `d02_f1_u01_range_request_and_reply_bounds` | PASS |
| F-U02 | `d02_f1_u02_mvcc_metadata_validation` | PASS |
| F-U03 | `d02_f1_u03_unallocated_and_future_entry_rejected` | PASS |
| F-U04 | `d02_f1_u04_immutable_schema_and_receipt_versions` | PASS |
| F-U05 | `d02_f1_u05_conflicting_name_requires_valid_entry` | PASS |
| F-U07 | `d02_f1_u07_pagination_exact_boundaries_and_bad_lookahead` | PASS |
| F-U08 | `d02_f1_u08_persisted_schema_admission_parity` | PASS |
| F-U09 | `d02_f1_u09_schema_integrity_format_compatibility` | PASS |
| F-U10 | `d02_f1_u10_literal_record_error_discriminators` | PASS |
| F-U15 | `d02_f1_u15_txn_response_decision_table` | PASS |
| F-U06/F-U11–F-U14/F-U16 | not implemented in this increment | NOT RUN |
| U01–U31 | all prior `d02_u*` retained and PASS | PASS |
| R01–R10 | `d02_r01…d02_r10` real etcd 3.6.17 | PASS (10/10) |
| QA01–QA10 | existing suite | PASS (95) |
| F-QA01–F-QA06 | runner log validator tests | NOT RUN |

Note: the original coarse PASS claims for the rows now covered by F‑U were insufficient;
the F‑U tests above add the concrete corruption/deadline/immutability discriminators.
