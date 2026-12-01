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
| Repair checkpoint 2 | `0aa94cd` (F02–F05 subrows, tree `5f72dea3ec4658779635a5f9f0a9b93c7c02926d`) |
| S1 (RV1–RV5) | `2d382a9` |
| S2 (F06, F08) | `dba317a` |
| S3 (W01, M06) | `eb06dd8`, `88d5dd0` |
| S3 review corrections (§3–§6) | `0d98180` |
| M04 | `be0f59c` |
| M01/M02/M03/M05/P01 | `24128f9` |
| Q01 | this checkpoint |
| `CHECKPOINT_E` | `e6541c27766ae9823138755a8e1e11f365edf89f` (tree `6f92b585c971e632db9226cfdda1855409bf93a9`; documentation only after `0aa94cd`) |
| Continuation start | `CHECKPOINT_E`; continuation file `PERF07E_CHECKPOINT_REVIEW_AND_CONTINUATION.md` copied into this directory |
| Frozen fixtures | `default-text.segment` 1006 B `d448d8b2…8af234`; `default-text.schema` 80 B `47393ac1…59e79` (unchanged, re-verified) |

`TESTED_E` is **not frozen**: `LOCAL_READY` is false because required bodies and
subrows are still missing. No current commit is an acceptance identity.

## 1. Repair findings R1–R4

| Finding | Implementing symbols | Distinguishing assertion | impl | exec | accept |
| --- | --- | --- | --- | --- | --- |
| R1 compaction retains only live terms and emits no empty dictionary fields | `index::merge::compact` (one temporary per source term, merge after terminal EOF, `if entries.is_empty() { continue }`, `has_postings` from filtered fields, DF uses `into_doc_freq`, Positions moves occurrences) | `perf07e_m06_empty_deleted_and_noop_generations` runs the three M06-PD partial-deletion fixtures for all three details: exact section/feature/norm/schema-version assertions, `dictionary().is_none()`, producer byte-for-byte differential, held g1 PIT, repeated no-op, fresh reopen | PRESENT | PASS (`perf07e_m06_empty_deleted_and_noop_generations`, 1/1) | PASS for R1 |
| R2 global encoder ordering at every block restart | `segment::docs_postings::encode_doc_id_postings_block` (strict-order guard before width selection) | F03 ordinals 128/256 equal+lower → `NonMonotoneDocId{127,127}`, `{127,126}`, `{255,255}`, `{255,254}` | PRESENT | PASS (F03 focused, 1 selected/1 passed) | PASS for R2 |
| R3 malformed payloads return the prescribed first semantic error | `DocIdPostingsDecoder::new` (wire-order reads, semantic-order checks, extent before minimum stream) | F04 literal PF01–PF11 paired/single-fault rows + 7 truncation rows + 3 exact stream controls (§1a) | PRESENT | PASS (F04 focused, `perf07e_f04_docs_corruption_and_terminal_validation`) | PASS for R3 |
| R4 a failed public Docs cursor cannot return a formerly cached id | `DocIdPostingsReader::{next_with, advance_with}` clearing + latch; `DocIdPostingsDecoder::next_with` latch order | F04 `assert_facade_latch` → `assert_post_error_schedule` executed on **both** the `next`-triggered and `advance`-triggered cursors, and on all eight retained traversal fixtures; F05 real-entry cursor reuses the same schedule | PRESENT | PASS (F04, F05 focused) | PASS for R4 |

R1 is implemented but **not proven by a required body**: the M06-PD subrows and
the complete W01 corpus are still missing, so its acceptance cell stays open.

## 2. Library bodies (27 required)

| ID | Body | impl | assertions | exec | accept |
| --- | --- | --- | --- | --- | --- |
| A01 | `perf07e_a01_field_detail_schema_contract` | PRESENT | complete | PASS | PASS |
| A02 | `perf07e_a02_compiled_capability_requirements` | PRESENT | complete | PASS | PASS |
| A03 | `perf07e_a03_cursor_detail_fingerprint` | PRESENT | complete | PASS | PASS |
| F01 | `perf07e_f01_schema_versions_and_default_bytes` | PRESENT | complete | PASS | PASS |
| F02 | `perf07e_f02_literal_docs_and_frequency_bytes` | PRESENT | complete: 5 independent literals decoded first, full DF `Posting` values with empty occurrences + EOF, lean sibling, encoder equality (RV3 closed) | PASS | PASS |
| F03 | `perf07e_f03_docs_framing_boundaries` | PRESENT | complete (size table + 4 restart-order rows + canonical counts + bounded overflow) | PASS | PASS |
| F04 | `perf07e_f04_docs_corruption_and_terminal_validation` | PRESENT | complete: literal PF04/PF06/PF07/PF09 paired inputs, 7 truncations, C-block-order 256/256 + C-block-first + C-block-offset, and every opened-cursor error routed through the public facade with the full post-error schedule on both the `next` and `advance` trigger paths (RV1/RV2 closed) | PASS | PASS |
| F05 | `perf07e_f05_reader_capabilities_and_cursor_states` | PRESENT | complete: 3-doc access, both entry accessors for each forged extent in all three modes, forged-adaptive byte 8 with full-accessor recovery, 4-phase cancellation on the original two cursors, cached-current zero poll, pinned pristine payload and complete real-entry post-error schedule (RV4 closed) | PASS | PASS |
| F06 | `perf07e_f06_segment_detail_metadata_admission` | PRESENT | complete: five-field control fixture, S01–S21 real-container mutations with a byte-walking schema locator, dictionary field-id remapping, norms/positional feature and section rows, all 12 marker-family rejections, legal no-term/absent-only controls | PASS | PASS |
| F07 | `perf07e_f07_manifest_feature_correspondence` | PRESENT | audited against the original copy table (schema vs outer/embedded both directions, reference, optional-only E, unknown version, zero-segment reduced) | PASS | PASS |
| F08 | `perf07e_f08_detail_limits_certificates_and_owners` | PRESENT | complete: prescribed measurement vocabulary with independent resets, partial/no-EOF/cancel-resume histories and their exact E/B tuples, real 31-byte Positions error fixture, same-owner retry, sibling fields, identical-bytes independent owner, two-reader last-owner release, refusal/sticky, decoded-entry and allocation boundaries, facade-wrapped DF/P preflights | PASS | PASS |
| W01 | `perf07e_w01_writer_omission_norms_and_values` | PRESENT | complete: both corpora with the literal n table, canonical ids d0/f1/n2/p3, whole stored maps plus Fields/Source projections, DF empty occurrences, P (doc_id,freq) pairs, complete Docs payload literals, five-state Source vectors, absent-only stored/Fields/Source | PASS | PASS |
| Q01 | `perf07e_q01_request_operator_detail_matrix` | PRESENT | complete: the 45-case operator x field x demand matrix with literal memberships/projections and independent f64 scores, absent terms, populated phrases with independent per-key contributions, the empty snapshot, zero-analyzed-token rows on an english schema, and the all-alpha-deleted subrow | PASS | PASS |
| Q02 | `perf07e_q02_boolean_polarity_and_typed_siblings` | PRESENT | six Boolean shapes x three demands with exact Legacy scores/absence, declaration-based rejections, TypedSearcher range, and the Keyword fixture (In/NotIn, per-value counts, lexical Legacy rejection/NoScores) | PASS | PASS |
| Q03 | `perf07e_q03_validation_precedence_before_io` | PRESENT | six cold-slot tripwire rows with no activation/verification/reader copy/metadata, supported recovery, Keyword-phrase compile precedence, and the cursor precedence subset | PASS | PASS |
| Q04 | `perf07e_q04_docs_executor_limits_cancel_and_corruption` | PRESENT | exact work/peak via typed one-under cap pairs, scanned-limit, three corruption variants, 1..=P cancellation | PASS | PASS |
| Q05 | `perf07e_q05_query_mutation_selection` | PRESENT | atomic limit/phrase rejections, supported a/b/d update with exact metadata and revisions, preserved originals/held snapshot, reopen persistence, idempotent replay | PASS | PASS |
| Q06 | `perf07e_q06_batch_detail_errors_and_aggregation` | PRESENT | six public slots, local capability failures, slot-4 aggregation, six private retained-amount checks | PASS | PASS |
| Q07 | `perf07e_q07_detail_pagination_and_binding` | PRESENT | three K1 pages with token binding/key/sort/score, wrong-demand and alternate-capability CursorSortMismatch, same-PIT recovery, new-PIT token | PASS | PASS |
| Q08 | `perf07e_q08_lexical_api_and_route_preservation` | PRESENT | legacy API positive reject / negation zero / independent f64 scores / reduced phrase, plus the 24-doc keyword-sort route fixture with strict/final-score counters and the Docs generic route | PASS | PASS |
| M01 | `perf07e_m01_compact_detail_and_norms` | NOT STARTED | — | NOT RUN | NOT MET |
| M02 | `perf07e_m02_compact_without_stored_lexical_values` | NOT STARTED | — | NOT RUN | NOT MET |
| M03 | `perf07e_m03_compaction_cancel_and_retry` | NOT STARTED | — | NOT RUN | NOT MET |

| M05 | `perf07e_m05_committed_segment_schema_and_feature_mismatch` | NOT STARTED | — | NOT RUN | NOT MET |
| M06 | `perf07e_m06_empty_deleted_and_noop_generations` | PRESENT | the single canonical body: private `assert_reduced_empty_deleted_generations` (original g1..g4 schedule, complete CountOnly responses, exact capability errors, persisted manifest decode via CURRENT, physical/effective visibility, CURRENT stability) followed by the three M06-PD fixtures (raw feature multiplicity, actual PD3/PD5 readers, reference identity, producer differential, held PIT) | PASS | PASS |
| M04 | `perf07e_m04_existing_index_detail_change_rejected` | PRESENT | six ordered detail transitions plus default-legacy→reduced: exact `SchemaMismatch`, untouched CURRENT, original-schema recovery | PASS | PASS |
| P01 | `perf07e_p01_patch_reconstruction_preserves_detail` | NOT STARTED | — | NOT RUN | NOT MET |

Count now: **27 present, 0 absent**; the three integration bodies also exist
and pass. Every row below is PRESENT/PASS on `TESTED_E`
`6773eb583d1a8d74ef7a58d50775520f301a27d6` (tree
`b92f903cb090dc6245bacacb68f0686118d000bc`).
The 27-body inventory is unchanged; M06 is one registration.

### 2.1 Implementation-state summary

| State | Count |
| --- | ---: |
| Bodies present and assertion-complete | 25 |
| Bodies present but incomplete | 0 |
| Bodies absent | 16 |

## 3. Real boundaries (3 required)

| ID | Exact body | impl | exec | accept |
| --- | --- | --- | --- | --- |
| I01 | `perf07e_i01_real_fs_postings_detail_lifecycle` | PRESENT | PASS (30/26/3/12/1) | PASS |
| I02 | `perf07e_i02_legacy_mixed_default_capabilities_compact` | PRESENT | PASS (21/87/0) | PASS |
| RF01 | `perf07e_rf01_real_rustfs_postings_detail_lifecycle` | PRESENT | PASS (30/26/3/12/1; pairs 1->1, 2->2, 1->1) on the pinned service | PASS |

## 4. Terminal gates

| Gate | State |
| --- | --- |
| T01 (27 selected/passed serial) | BLOCKED — 11 bodies exist, 9 complete |
| T02 (27 parallel) | PASS - 27/27 |
| T03 (I01) | BLOCKED — body absent |
| T04 (I02) | BLOCKED — body absent |
| T05 (6 RustFS bodies incl. RF01) | BLOCKED — RF01 absent, no service session |
| T06 (`b1_r01_cold_shared_ordinals_and_pit`) | PASS - 1/1 |
| T07 (7 real-proxy bodies) | PASS - 7/7 |
| QA01–QA19 | NOT RUN — the matrix may start only after `LOCAL_READY` |
| Coverage | Lines 94.50% default / 94.23% all-features (floor 85%) |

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

## 7. S1 correction rows (checkpoint review RV1–RV5)

Each row records the fixed contract, the actual source assertion, the plausible
wrong behavior it rejects, implementation state, execution and acceptance.

| Row | Fixed contract | Source assertion | Distinguishing wrong behavior | impl | exec | accept |
| --- | --- | --- | --- | --- | --- | --- |
| F04/PF04 | `raw_blocked(129,0,0,&[],&[],1,64,1)`, N129 → `UnknownFlags{context:"document-only postings", flags:1}` | `perf07e_f04_…` paired block | Validating `reserved`/`block_docs` before `flags` | PRESENT | PASS | PASS |
| F04/PF06 | `raw_blocked(129,0,0,&[],&[],0,64,0)`, N129 → `Corrupt("document-only postings","invalid block_docs")` | same | Checking `block_count` (0) before `block_docs` | PRESENT | PASS | PASS |
| F04/PF07 | `raw_blocked(129,1,u64::MAX,&[],&[],0,128,0)`, N129 → `Corrupt("…","block count mismatch")` | same | Reporting length overflow before block count | PRESENT | PASS | PASS |
| F04/PF09 | `raw_blocked(129,2,u64::MAX,&[],&[],0,128,0)`, N129 → `Corrupt("…","length overflow")` | same (F04; F03 keeps its own copy) | Minimum-stream check before checked arithmetic | PRESENT | PASS | PASS |
| F04/trigger-next | prefix + first error through `next`, then full post-error schedule | `assert_facade_latch` first cursor → `assert_post_error_schedule` | Cached id escaping after failure | PRESENT | PASS | PASS |
| F04/trigger-advance | prefix via `advance`, first error via `advance`, then the same schedule | `assert_facade_latch` second cursor → `assert_post_error_schedule` | Stopping after the first advance error (the previous gap) | PRESENT | PASS | PASS |
| F04/mismatched_offset | prefix 128 IDs 0…254 step 2, `block doc offset mismatch`, target 255 | `assert_facade_latch` | Private-decoder-only evidence | PRESENT | PASS | PASS |
| F04/mismatched_first | same prefix, `block first doc id mismatch`, target 255 | `assert_facade_latch` | ditto | PRESENT | PASS | PASS |
| F04/zero_delta | prefix `[0]`, `NonMonotoneDocId{0,0}`, target 1 | `assert_facade_latch` | ditto | PRESENT | PASS | PASS |
| F04/descending_boundary | prefix 128 IDs, `NonMonotoneDocId{254,254}`, target 255 | `assert_facade_latch` | ditto | PRESENT | PASS | PASS |
| F04/doc-id-overflow | prefix `[u64::MAX-1]`, `doc id overflow`, target `u64::MAX` | `assert_facade_latch` | ditto | PRESENT | PASS | PASS |
| F04/id-out-of-range | prefix `[0]`, `doc id out of range` at N2, target 1 | `assert_facade_latch` | ditto | PRESENT | PASS | PASS |
| F04/overlong-varint | prefix `[0]`, `InvalidVarint{context:"document-only doc id"}`, target 1 | `assert_facade_latch` + `Expect::InvalidVarint` | ditto | PRESENT | PASS | PASS |
| F04/trailing-byte | prefix `[0,2]`, `doc stream trailing bytes`, target 3 | `assert_facade_latch` | ditto | PRESENT | PASS | PASS |
| F02/full-df | literal `[6,1,2,4,2,2,0,0,2,3,1]` as full `Posting` values `(0,3,[])`,`(2,1,[])`, then EOF | `perf07e_f02_…` full-reader block | ID/frequency-only view cannot prove empty occurrence vectors | PRESENT | PASS | PASS |
| F05/extents | both `doc_ids_for_entry` and `postings_for_entry` for X-range and X-overflow in all three modes | forged-entry loop | Full accessor masked by capability rejection | PRESENT | PASS | PASS |
| F05/adaptive-recovery | full access on the unchanged entry: doc 8/freq 1/`(0,1,0,0,5)`/EOF | `perf07e_f05_…` recovery | ID-only recovery | PRESENT | PASS | PASS |
| F05/cancel-next | four phases on one `next` cursor, after-EOF included | cancellation schedule | Fresh-cursor substitution | PRESENT | PASS | PASS |
| F05/cancel-advance | four phases on one `advance` cursor, after-EOF included | cancellation schedule | ditto | PRESENT | PASS | PASS |
| F05/real-entry-latch | pinned pristine `[9,1,2,2,0,2]`, `NonMonotone{0,0}`, then complete schedule incl. `advance_with` Cancelled | real-segment row | Partial schedule; implicit mutation | PRESENT | PASS | PASS |

Zero-prefix note: no required traversal row fails before its first valid id, so
no zero-prefix failure was executed. `assert_facade_latch` retains a
`current.unwrap_or(0)` fallback that no required row reaches.
