# PERF-07-E acceptance inventory

**State: NOT READY.** `LOCAL_READY` is false and `REMOTE_READY` is false. This
file is the single semantic assertion inventory required by the
repair-and-completion amendment §8.1. A body name, a focused pass, and complete
feature acceptance are three different facts and are recorded separately.

Legend:
- **impl**: NOT STARTED / PARTIAL / PRESENT.
- **assertions**: the prescribed subrows, with every required literal.
- **exec**: the exact command actually run on the recorded source, or NOT RUN.
- **accept**: PASS only when the exact path and all required assertions executed.

## 0. Measured identities

| Fact | Value |
| --- | --- |
| `BASE_E` | `d9982633058e30f7a9e8be0a4432e6fb408f69cf` (tree `804de447759adac0350ac763564e8564104cbe96`) |
| `REVIEWED_E` | `cb0c8ce4837f6938ced87a0fd97753a59e518e69` (tree `b8ce1eeb740a508d88a82ad385b546c1b6ccc2ba`) |
| `START_E` | `cb0c8ce4837f6938ced87a0fd97753a59e518e69` (remote E head and local branch agreed; clean tree) |
| Repair checkpoint 1 | `21119f8` (compaction liveness, encoder ordering, decoder precedence) |
| Repair checkpoint 2 | `0aa94cd` (F02–F05 subrows) |
| Frozen fixtures | `default-text.segment` 1006 B `d448d8b2…8af234`; `default-text.schema` 80 B `47393ac1…59e79` (unchanged, re-verified) |

`TESTED_E` is **not frozen**: `LOCAL_READY` is false because required bodies and
subrows are still missing. No current commit is an acceptance identity.

## 1. Repair findings R1–R4

| Finding | Implementing symbols | Distinguishing assertion | impl | exec | accept |
| --- | --- | --- | --- | --- | --- |
| R1 compaction retains only live terms and emits no empty dictionary fields | `index::merge::compact` (one temporary per source term, merge after terminal EOF, `if entries.is_empty() { continue }`, `has_postings` from filtered fields, DF uses `into_doc_freq`, Positions moves occurrences) | M06-PD rows (NOT STARTED); W01 full corpus (PARTIAL) | PRESENT | NOT RUN (no E body exercises all-dead lexical compaction yet) | NOT MET |
| R2 global encoder ordering at every block restart | `segment::docs_postings::encode_doc_id_postings_block` (strict-order guard before width selection) | F03 ordinals 128/256 equal+lower → `NonMonotoneDocId{127,127}`, `{127,126}`, `{255,255}`, `{255,254}` | PRESENT | PASS (F03 focused, 1 selected/1 passed) | PASS for R2 |
| R3 malformed payloads return the prescribed first semantic error | `DocIdPostingsDecoder::new` (wire-order reads, semantic-order checks, extent before minimum stream) | F04 PF01–PF11 + 7 truncation rows + 3 stream controls | PRESENT | PASS (F04 focused) | PASS for R3 |
| R4 a failed public Docs cursor cannot return a formerly cached id | `DocIdPostingsReader::{next_with, advance_with}` clearing + latch; `DocIdPostingsDecoder::next_with` latch order | F04 `assert_facade_latch` (next and advance entry, latch on `advance(old)`, Cancelled first, latch after cancel, target 0 for pre-first rows); F05 real-segment late corruption | PRESENT | PASS (F04, F05 focused) | PASS for R4 |

R1 is implemented but **not proven by a required body**: the M06-PD subrows and
the complete W01 corpus are still missing, so its acceptance cell stays open.

## 2. Library bodies (27 required)

| ID | Body | impl | assertions | exec | accept |
| --- | --- | --- | --- | --- | --- |
| A01 | `perf07e_a01_field_detail_schema_contract` | PRESENT | complete | PASS | PASS |
| A02 | `perf07e_a02_compiled_capability_requirements` | PRESENT | complete | PASS | PASS |
| A03 | `perf07e_a03_cursor_detail_fingerprint` | PRESENT | complete | PASS | PASS |
| F01 | `perf07e_f01_schema_versions_and_default_bytes` | PRESENT | complete | PASS | PASS |
| F02 | `perf07e_f02_literal_docs_and_frequency_bytes` | PRESENT | complete (5 literal payloads decoded first, then encoder equality) | PASS | PASS |
| F03 | `perf07e_f03_docs_framing_boundaries` | PRESENT | complete (size table + 4 restart-order rows + canonical counts + bounded overflow) | PASS | PASS |
| F04 | `perf07e_f04_docs_corruption_and_terminal_validation` | PRESENT | complete (single-fault table, PF01–PF11, 7 truncations, C-block-order 256/256, C-block-first, C-block-offset, facade latch) | PASS | PASS |
| F05 | `perf07e_f05_reader_capabilities_and_cursor_states` | PRESENT | complete (3-doc access, forged entries, forged-adaptive byte 8, 4 cancellation phases, cached-current zero poll, real-segment failed current) | PASS | PASS |
| F06 | `perf07e_f06_segment_detail_metadata_admission` | PARTIAL | missing S01–S21 real-container mutations and the 12 marker-family pairs; current body has only builder-level controls | PASS (partial body only) | NOT MET |
| F07 | `perf07e_f07_manifest_feature_correspondence` | PRESENT | audited against the original copy table (schema vs outer/embedded both directions, reference, optional-only E, unknown version, zero-segment reduced) | PASS | PASS |
| F08 | `perf07e_f08_detail_limits_certificates_and_owners` | NOT STARTED | — | NOT RUN | NOT MET |
| W01 | `perf07e_w01_writer_omission_norms_and_values` | PARTIAL | has the 3-document subset only; missing the U six-document corpus, Keyword counterpart, five-state boundary, full occurrence tables, no-document and absent-only controls | PASS (subset only) | NOT MET |
| Q01 | `perf07e_q01_request_operator_detail_matrix` | NOT STARTED | — | NOT RUN | NOT MET |
| Q02 | `perf07e_q02_boolean_polarity_and_typed_siblings` | NOT STARTED | — | NOT RUN | NOT MET |
| Q03 | `perf07e_q03_validation_precedence_before_io` | NOT STARTED | — | NOT RUN | NOT MET |
| Q04 | `perf07e_q04_docs_executor_limits_cancel_and_corruption` | NOT STARTED | — | NOT RUN | NOT MET |
| Q05 | `perf07e_q05_query_mutation_selection` | NOT STARTED | — | NOT RUN | NOT MET |
| Q06 | `perf07e_q06_batch_detail_errors_and_aggregation` | NOT STARTED | — | NOT RUN | NOT MET |
| Q07 | `perf07e_q07_detail_pagination_and_binding` | NOT STARTED | — | NOT RUN | NOT MET |
| Q08 | `perf07e_q08_lexical_api_and_route_preservation` | NOT STARTED | — | NOT RUN | NOT MET |
| M01 | `perf07e_m01_compact_detail_and_norms` | NOT STARTED | — | NOT RUN | NOT MET |
| M02 | `perf07e_m02_compact_without_stored_lexical_values` | NOT STARTED | — | NOT RUN | NOT MET |
| M03 | `perf07e_m03_compaction_cancel_and_retry` | NOT STARTED | — | NOT RUN | NOT MET |
| M04 | `perf07e_m04_existing_index_detail_change_rejected` | NOT STARTED | — | NOT RUN | NOT MET |
| M05 | `perf07e_m05_committed_segment_schema_and_feature_mismatch` | NOT STARTED | — | NOT RUN | NOT MET |
| M06 | `perf07e_m06_empty_deleted_and_noop_generations` | NOT STARTED | includes the 3 required M06-PD partial-deletion fixtures (none written) | NOT RUN | NOT MET |
| P01 | `perf07e_p01_patch_reconstruction_preserves_detail` | NOT STARTED | — | NOT RUN | NOT MET |

Count: 9 PASS, 2 PARTIAL (F06, W01), 16 NOT STARTED.

### 2.1 Implementation-state summary

| State | Count |
| --- | ---: |
| Bodies present and assertion-complete | 9 |
| Bodies present but incomplete | 2 |
| Bodies absent | 16 |

## 3. Real boundaries (3 required)

| ID | Exact body | impl | exec | accept |
| --- | --- | --- | --- | --- |
| I01 | `perf07e_i01_real_fs_postings_detail_lifecycle` | NOT STARTED; `tests/common/perf07e.rs` absent | NOT RUN | NOT MET |
| I02 | `perf07e_i02_legacy_mixed_default_capabilities_compact` | NOT STARTED | NOT RUN | NOT MET |
| RF01 | `perf07e_rf01_real_rustfs_postings_detail_lifecycle` | NOT STARTED | NOT RUN (no service attempted; a service run without the body would be a false gate) | NOT MET |

## 4. Terminal gates

| Gate | State |
| --- | --- |
| T01 (27 selected/passed serial) | BLOCKED — 11 bodies exist, 9 complete |
| T02 (27 parallel) | BLOCKED |
| T03 (I01) | BLOCKED — body absent |
| T04 (I02) | BLOCKED — body absent |
| T05 (6 RustFS bodies incl. RF01) | BLOCKED — RF01 absent, no service session |
| T06 (`b1_r01_cold_shared_ordinals_and_pit`) | NOT RUN |
| T07 (7 real-proxy bodies) | NOT RUN |
| QA01–QA19 | NOT RUN — the matrix may start only after `LOCAL_READY` |
| Coverage (both regimes) | NOT MEASURED |

## 5. Adversarial counterexamples required by the amendment

| Counterexample | Evidence |
| --- | --- |
| Equal/decreasing id at a block restart | F03 ordinals 128/256 (R2) |
| Paired-fault header precedence | F04 PF01–PF11 (R3) |
| Failed public cursor returning a cached id | F04 `assert_facade_latch`, F05 real-segment row (R4) |
| Forged one-byte adaptive-family entry selecting actual byte 8 | F05 forged-adaptive control: both accessors return `Corrupt{"adaptive postings","invalid occurrence marker"}` |
| Corrupt final document after earlier valid ones | F04 `L-corrupt`, `L-terminal`; F05 late-corruption row |
| Real stream-mutation boundary oracle 256/256 | F04 `C-block-order` (was previously a 254/254 directory substitution) |
| Compaction retains an empty dictionary field | NOT PROVEN — M06-PD absent |
| Changed-detail manifest referencing valid old bytes | F07 (manifest codec level); M05 absent |
| All-deleted compaction / held PIT | NOT PROVEN — M06 absent |
| Old cursor with a new PIT | NOT PROVEN — Q07/T03 phase 4 absent |
| Scored absent Docs term / negated phrase / `Or(MatchAll, …)` | A02 |

## 6. Scope and regression protection

- Protected B/C/D bodies and historical fixtures: unchanged (full `--lib`, and
  the last full `--workspace --all-targets` run before this checkpoint, pass).
- Frozen pre-E fixtures: byte-identical, re-verified by hash.
- No production visibility widening, no new public API, no workflow/lock/
  toolchain change.
