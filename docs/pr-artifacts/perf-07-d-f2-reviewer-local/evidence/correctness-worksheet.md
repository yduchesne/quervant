# Reviewer-local correctness traceability matrix

Tested executable source: `5624c039df0181f748652f3f6acf9ecd6064f4ee` (tree `a07f06cda385ee9510843e20725f852c9aea7047`). Line ranges are from that immutable revision.

| Test | Source and line | Invariant and literal oracle | Adversarial/boundary proof | Receipts | Status |
|---|---|---|---|---|---|
| X01 | `crates/quervant-core/src/search/execute.rs:4059` `perf07d_x01_unscored_shape_validation_and_ledger` | 8 physical/3 live; IDs0/1/2; 9 entries/384 bytes; work19; zero 7-tuple/ledger; pointer+capacity preserved | late ZeroFrequency7, shape/summary errors, zero-live, move counts | `evidence/commands/d-serial.json` + `.raw.b64`; `d-parallel` | PASS |
| Q01 | `crates/quervant-core/src/search/unified.rs:13308` `perf07d_q01_query_demand_differential_matrix` | 100 searches; per-request Legacy bits or zero 7-tuple; full first/repeat equality | empty/negative/typed/MatchAll and cursor tuples | `d-serial`, `d-parallel` | PASS |
| Q02 | `crates/quervant-core/src/search/unified.rs:13593` `perf07d_q02_strict_routes_masks_and_refusals` | M thresholds; native C `(12,12,0)`/warm `(0,0,0)`; actual B1 ResourceBudget sticky refusal + healthy owner | masks, B/C forcing, B3 refusal | `d-serial`, `d-parallel` | PASS |
| Q03 | `crates/quervant-core/src/search/unified.rs:14095` `perf07d_q03_sort_projection_and_cursor_matrix` | 54 attempts/52 successes/108 hits/40 tokens; Legacy bits; literal sort tuples | cross-demand rejection; JSON `I64(2)`; geo distance | `d-serial`, `d-parallel` | PASS |
| Q04 | `crates/quervant-core/src/search/unified.rs:14397` `perf07d_q04_count_only_and_aggregation` | 18 queries; Count5/Sum70; grouped keys `[1,4,2,n LE64]`; CountOnly empty | empty/singleton/delete/PIT; bad key selected only | `d-serial`, `d-parallel` | PASS |
| Q05 | `crates/quervant-core/src/search/unified.rs:14762` `perf07d_q05_limits_cancellation_and_recovery` | two-field 12-doc; one-below/exact limits; P=42/33; complete recovery | all cancellation points and pre-cancelled | `d-serial`, `d-parallel` | PASS |
| Q06 | `crates/quervant-core/src/search/unified.rs:15011` `perf07d_q06_corruption_and_error_precedence` | 38 searches; F/P/F+D/P+D; cap5/6 with 30 varints/bytes; phrase positions>0 | independent probes and paired recoveries | `d-serial`, `d-parallel` | PASS |
| Q07 | `crates/quervant-core/src/search/unified.rs:15327` `perf07d_q07_legacy_norms_and_sibling_contracts` | 25 calls; injected DfAboveN/MissingIdf; real normless Legacy29/NoScores30,31/CountOnly2; siblings | independent corrupted owners; default=explicit Legacy | `d-serial`, `d-parallel` | PASS |
| Q08 | `crates/quervant-core/src/search/unified.rs:15818` `perf07d_q08_empty_singleton_and_concurrent_owners` | 13 searches; 8 edge/4 workers/1 parent; worker seven-zero; parent positive | empty/singleton/absent/delete; concurrent isolation | `d-serial`, `d-parallel` | PASS |
| B01 | `crates/quervant-core/src/search/batch.rs:894` `perf07d_b01_mixed_demands_and_slot_memory` | R=1747+18F; f32 `0x3f317218`; retained1085/121/0; release zero | R-1 failure, private invalid slot | `d-serial`; `rustfs-regression` separate B1 real-service | PASS |
| B02 | `crates/quervant-core/src/search/batch.rs:1085` `perf07d_b02_pinned_cursor_demand_and_budget` | 11 calls; original PIT call9; fresh total8; stale PIT mismatch | cross-demand token rejection | `d-serial`, `d-parallel` | PASS |
| I01 | `crates/quervant-core/tests/perf06_c2_physical.rs:3564` `perf07d_i01_real_fs_demand_mutations_pit_compaction` | fixed pages; g2/g3/g4; compact7/3 then no-op; 47/73/15/stale1; teardown | Fs mutation/PIT/compaction | `evidence/commands/physical.json` + `.raw.b64` | PASS |
| RF01 | `crates/quervant-core/tests/pr15g_b_rustfs.rs:1361` `perf07d_rf01_real_rustfs_demand_cold_and_pit` | 39/27/5/stale1; providers1→1,2→2,1→1; CountOnly generation/view; Legacy tokens | cold reopen/compaction/tombstone | `evidence/commands/rustfs-d.json` + `.raw.b64` | PASS |

## Focused receipt index

- X01/Q01–Q08/B01/B02: `evidence/commands/d-serial.json` + `.raw.b64` and `evidence/commands/d-parallel.json` + `.raw.b64`.
- B regression: `evidence/commands/b-regression.json` + `.raw.b64`.
- C regression: `evidence/commands/c-regression.json` + `.raw.b64`.
- I01: `evidence/commands/physical.json` + `.raw.b64`.
- RF01: `evidence/commands/rustfs-d.json` + `.raw.b64`.
- Real-service B1: `evidence/commands/rustfs-regression.json` + `.raw.b64`.

### Exact archived paths

`evidence/commands/d-serial.json`, `evidence/commands/d-serial.raw.b64`,
`evidence/commands/d-parallel.json`, `evidence/commands/d-parallel.raw.b64`,
`evidence/commands/b-regression.json`, `evidence/commands/b-regression.raw.b64`,
`evidence/commands/c-regression.json`, `evidence/commands/c-regression.raw.b64`,
`evidence/commands/physical.json`, `evidence/commands/physical.raw.b64`,
`evidence/commands/rustfs-d.json`, `evidence/commands/rustfs-d.raw.b64`,
`evidence/commands/rustfs-regression.json`, `evidence/commands/rustfs-regression.raw.b64`.
