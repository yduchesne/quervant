# D02-F2 correctness admission

Residual defects confirmed by source inspection at `81fbe18c…` and closed:

| F1-R | Defect at START | Closure |
|---|---|---|
| R01 | `load_entry_inner` discarded `decode_name_at`'s result and never compared `binding.index_id` to the loaded id, so a valid binding to a *different allocated* index was accepted and could be renamed/deleted. | Re-validate the actual pair, require `binding == expected`, `binding.index_id == id`, and reject a tombstone that points at itself. |
| R02 | `SchemaRecord::decode` copied `descriptor_len` bytes before the 32 KiB cap/remainder/SHA check; `RoutingTopology::decode` leaked caller `InvalidInput` for a persisted out-of-range count. | Exact remainder `len+32`, embedded SHA verified on the borrowed slice before `to_vec`; persisted count error → `CorruptMetadata`. |
| R03 | `range` updated `last_header_revision` without a final strict deadline check; `list_page` started the budget after limit validation; internal invalid `TxnSpec` mapped to `Unavailable`; a late acknowledged mutation could return success; `connect` checked the deadline before building the bounded client; `new` normalized `//`; bracketed hosts were not proven IPv6. | All corrected exactly per plan §3.3/§3.4. |

New regressions (executed, PASS): `d02_f2_u01_live_name_binding_points_to_other_allocated_id`,
`d02_f2_u01_tombstone_binding_context_is_not_bypassed`,
`d02_f2_u02_record_bounds_digest_and_persisted_routing_errors`,
`d02_f2_u03_endpoint_and_strict_publication_boundaries`.

## Remaining mandatory inventory NOT implemented (blocks full F2 acceptance)

- Scripted `ScriptKv` harness and F-U06, F-U11, F-U12, F-U13, F-U14, F-U16.
- Full subcase completion across F-U01–U05, U07–U10, U15 and original U01–U31 rows.
- Real-harness rewrite: direct etcd-client raw MVCC oracle, async bounded process
  ownership/reaping, expanded R01–R10 subcases, 25-child ready/reap roster, R06
  ten corruption fixtures, R07 negative-TLS matrix, R09 copied foreign state.
- `tests/etcd/run.sh` `validate_log` oracle and `tests/qa/test_workflow.py`
  F-QA01–F-QA06.

These are recorded as NOT RUN in `test-traceability.md`; the candidate is **not**
terminal-accepted and no merged-coverage group was executed.
