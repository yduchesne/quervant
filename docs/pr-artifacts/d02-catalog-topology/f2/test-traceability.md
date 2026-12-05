# D02-F2 test traceability

| Row | Symbol | Status |
|---|---|---|
| N-U01a | `d02_f2_u01_live_name_binding_points_to_other_allocated_id` | PASS |
| N-U01b | `d02_f2_u01_tombstone_binding_context_is_not_bypassed` | PASS |
| N-U02 | `d02_f2_u02_record_bounds_digest_and_persisted_routing_errors` | PASS |
| N-U03 | `d02_f2_u03_endpoint_and_strict_publication_boundaries` | PASS |
| F-U01–U05,U07–U10,U15 | prior `d02_f1_*` retained | PASS (subset; full subcases NOT complete) |
| F-U06,F-U11–U14,F-U16 | — | NOT RUN (harness not implemented) |
| U01–U31 | prior `d02_u*` retained | PASS (coarse; full subcases NOT complete) |
| R01–R10 | `d02_r01…d02_r10` real etcd | PASS (10/10) on original subcases only |
| R01–R10 expanded subcases / 25-child roster | — | NOT RUN |
| F-QA01–F-QA06 | — | NOT RUN |
| QA01–QA10 | existing suite | PASS (95) |

No row above is claimed as full F1/F2 acceptance; the coarse U/R PASS entries
retain the gaps enumerated in `correctness-admission.md`.
