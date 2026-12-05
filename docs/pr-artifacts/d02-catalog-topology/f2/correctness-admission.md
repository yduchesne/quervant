# D02-F2 correctness admission

Open F1 findings, all closed and proven at `TESTED_F2` = `0358fb54ab6d21045b16c04a3392999230cdd5dc`:

| F1-R | Defect at START | Closure and proof |
|---|---|---|
| R01 | `load_entry_inner` discarded `decode_name_at`'s result; a name binding to a *different allocated* index was accepted, so get/rename/replace/begin could read or delete the wrong name. | Re-validate the actual pair and require `binding == expected`, `binding.index_id == id`, and that a tombstone never points at itself. Proved by `d02_f2_u01_live_name_binding_points_to_other_allocated_id` (all read + mutation siblings reject `CorruptMetadata`, zero Txn, full MVCC snapshot unchanged), `d02_f2_u01_tombstone_binding_context_is_not_bypassed`, and real R06 fixture 5 (two live-ID association phases). |
| R02 | `SchemaRecord::decode` copied `descriptor_len` bytes before the 32 KiB cap/remainder/embedded-SHA check; persisted out-of-range routing counts leaked `InvalidInput`. | Bounds + exact remainder + borrowed-slice SHA verified before the first copy; `RoutingTopology::decode` maps persisted count failure to `CorruptMetadata` (caller `new` keeps `InvalidInput`). Proved by `d02_f2_u02_record_bounds_digest_and_persisted_routing_errors` and R06 fixtures 3/10. |
| R03 | `range` published `last_header_revision` without a final strict deadline check; `list_page` started the budget after limit validation; internal invalid `TxnSpec` mapped to `Unavailable`; a late acknowledged mutation could return success; `connect` checked the deadline before building the bounded client; `new` normalized `//`; bracketed hosts were not proven IPv6. | All corrected. Proved by F-U13 (equality/no-poll/`finish_read`), F-U14 (one budget, ready-at-equality withheld, no Txn after pre-send expiry), F-U15-integration (full decision table incl. late acknowledgement), and `d02_f2_u03_endpoint_and_strict_publication_boundaries`. |

## Test-inventory completion (F1-P §7–9)

Six previously missing families were implemented: **F-U06, F-U11, F-U12, F-U13,
F-U14, F-U16**, plus an **F-U15 store-integration** variant. The test fake gained a
recorded `RangeSpec` log, a full MVCC snapshot oracle, atomic raw `apply_changes`, and
a finite `ScriptKv` with exact-spec matching, a drop witness and drain assertions.

The real harness was rewritten: direct `etcd-client` raw MVCC oracle, async bounded
process ownership/reaping with `D02_CHILD_READY`/`D02_CHILD_REAP`/`D02_REAL_PASS`
receipts, expanded R01–R10, a sourceable `run.sh` with an independent `validate_log`
roster oracle, and F-QA01–F-QA06 runner tests. No mandatory subcase remains unimplemented.
