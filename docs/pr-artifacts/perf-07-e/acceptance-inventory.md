# PERF-07-E acceptance inventory

**State: NOT READY.** `LOCAL_READY` is false and `REMOTE_READY` is false. This
file records exactly what exists, what passes, and what is missing so the closed
terminal gate is auditable. No row below may be read as acceptance.

Legend: **PASS** = implemented with the prescribed assertions and executed on
the recorded source; **OPEN** = required body/row not implemented; **BLOCKED** =
cannot be completed in this session.

## Implementation inventory (§§4–7)

| Plan item | Implementing symbols | State |
| --- | --- | --- |
| Public `PostingsDetail`, default, builder, validation | `contract::schema::{PostingsDetail, FieldDefinition::{with_postings_detail, has_reduced_postings_detail}}`, `SchemaError::InvalidPostingsDetail` | PASS |
| Canonical descriptor v2 + decode v1/v2, tag helpers | `segment::schema::{CodecSchema::{encode,decode_metered,has_reduced_postings_detail}, postings_detail_tag, postings_detail_from_tag}`, `CodecField::postings_detail` | PASS |
| Required feature + support list | `segment::format::{FEATURE_FIELD_POSTINGS_DETAIL, SUPPORTED_FEATURES}` | PASS |
| Capability error | `segment::error::SegmentError::PostingsCapabilityUnavailable` | PASS |
| True document-only codec | `segment::docs_postings::{encode_doc_id_postings_block, DocIdPostingsDecoder, is_doc_id_marker}` | PASS |
| Closed postings buffer / doc-id facade | `segment::postings::{TermPostingsBuffer, DocIdPosting, DocIdPostingsReader}`, `compact_varint_len` visibility | PASS |
| Builder mode-directed accumulation + family/section separation | `segment::build::{SegmentBuilder::build, analyze_document}` | PASS |
| Reader metadata admission | `segment::reader::decode_metadata` (E block), `VerifiedSegmentState::has_postings_detail` | PASS |
| Reader accessors | `SegmentReader::{doc_ids, doc_ids_for_entry, postings, postings_for_entry, open_postings_entry, postings_extent}` | PASS |
| Compaction | `index::merge::{compact, source_field_lengths, build_merged_segment}` | PASS |
| Manifest encode/decode correspondence | `segment::manifest::Manifest::{encode,decode}` | PASS |
| Committed admission order | `index::mod::load_committed_at` | PASS |
| Writer/merge manifest feature propagation | `index::writer` (manifest build), `index::merge` (manifest build) | PASS |
| Reconstruction predicate | `index::reconstruct::reconstruct_from_segment` | PASS |
| Shared capability validator + three entry points | `search::plan::validate_postings_requirements`, `LexicalSearcher::search`, `UnifiedSearcher::{execute_unified, select_keys}` | PASS |
| Docs membership execution | `search::execute::{LeafData::DocsOnly, DocTermPostings, build_leaf_data, matches, entry_upper_bound, match_set, score_segment}` | PASS |
| Route decline + select_keys stats filter | `search::unified::{single_term_postings_eligible, select_keys}` | PASS |
| Reduced-schema cursor fingerprint | `search::unified_cursor::fingerprint` | PASS |

## Test inventory (27 required library bodies)

| ID | Body | State |
| --- | --- | --- |
| A01 | `perf07e_a01_field_detail_schema_contract` | PASS |
| A02 | `perf07e_a02_compiled_capability_requirements` | PASS |
| A03 | `perf07e_a03_cursor_detail_fingerprint` | PASS |
| F01 | `perf07e_f01_schema_versions_and_default_bytes` | PASS |
| F02 | `perf07e_f02_literal_docs_and_frequency_bytes` | PASS |
| F03 | `perf07e_f03_docs_framing_boundaries` | PASS |
| F04 | `perf07e_f04_docs_corruption_and_terminal_validation` | PASS |
| F05 | `perf07e_f05_reader_capabilities_and_cursor_states` | PASS |
| F06 | `perf07e_f06_segment_detail_metadata_admission` | PASS |
| F07 | `perf07e_f07_manifest_feature_correspondence` | PASS |
| F08 | `perf07e_f08_detail_limits_certificates_and_owners` | OPEN |
| W01 | `perf07e_w01_writer_omission_norms_and_values` | PASS |
| Q01 | `perf07e_q01_request_operator_detail_matrix` | OPEN |
| Q02 | `perf07e_q02_boolean_polarity_and_typed_siblings` | OPEN |
| Q03 | `perf07e_q03_validation_precedence_before_io` | OPEN |
| Q04 | `perf07e_q04_docs_executor_limits_cancel_and_corruption` | OPEN |
| Q05 | `perf07e_q05_query_mutation_selection` | OPEN |
| Q06 | `perf07e_q06_batch_detail_errors_and_aggregation` | OPEN |
| Q07 | `perf07e_q07_detail_pagination_and_binding` | OPEN |
| Q08 | `perf07e_q08_lexical_api_and_route_preservation` | OPEN |
| M01 | `perf07e_m01_compact_detail_and_norms` | OPEN |
| M02 | `perf07e_m02_compact_without_stored_lexical_values` | OPEN |
| M03 | `perf07e_m03_compaction_cancel_and_retry` | OPEN |
| M04 | `perf07e_m04_existing_index_detail_change_rejected` | OPEN |
| M05 | `perf07e_m05_committed_segment_schema_and_feature_mismatch` | OPEN |
| M06 | `perf07e_m06_empty_deleted_and_noop_generations` | OPEN |
| P01 | `perf07e_p01_patch_reconstruction_preserves_detail` | OPEN |

Count: 11 PASS / 16 OPEN.

## Real-boundary inventory (3 required)

| ID | Target/body | State |
| --- | --- | --- |
| I01 | `tests/perf06_c2_physical.rs::perf07e_i01_real_fs_postings_detail_lifecycle` | OPEN |
| I02 | `tests/pr07_compatibility.rs::perf07e_i02_legacy_mixed_default_capabilities_compact` | OPEN |
| RF01 | `tests/pr15g_b_rustfs.rs::rf01_real_rustfs_postings_detail_lifecycle` | OPEN |

The shared helper `tests/common/perf07e.rs` is not created.

## Cross-component matrix (§8.2)

Rows whose consumer is exercised by a PASS body: field/schema construction (A01,
F01, W01), segment writer (F02/F03/W01), public full/doc-frequency readers (F05),
new document-id reader (F05), manifest/open (F06, F07). Rows with no E body yet:
query planning/execution (Q01-Q04), CountOnly/aggregates (Q01/Q02/Q06), query
mutation selection (Q05), batch (Q06), cursors/PIT (Q07), committed bootstrap
(M01-M06), explicit-key patch/reconstruction (P01), LexicalSearcher/route
preservation (Q08).

## Terminal gates

| Gate | State |
| --- | --- |
| T01 (27 selected/passed) | BLOCKED - 11 bodies exist |
| T02 (27 parallel) | BLOCKED |
| T03 (I01) | BLOCKED - body missing, terminal counts not printed |
| T04 (I02) | BLOCKED |
| T05-T07 (real service) | BLOCKED - RF01 missing; no service session attempted |
| QA01-QA19 | NOT RUN - the matrix may only start after LOCAL_READY |
| Coverage | NOT MEASURED for this candidate |

## Adversarial counterexamples required by §3.3

| Counterexample | Evidence |
| --- | --- |
| Scored absent `Docs` term | A02 `Or(MatchAll, Term(d,absent))` and `And(Term(d,alpha),Term(p,absent))` rows |
| Negated phrase on a frequency-only field | A02 `Not(Phrase(f,...))` row |
| `Or(MatchAll, positive Docs term)` | A02 row |
| Reduced schema with no postings | F06 no-term E segment |
| Marker 4 mistaken for frequency-free | F02 (marker 6 frequency stream decoded as real frequencies), W01 marker family check |
| Final corrupt document after earlier valid documents | F04 (second id delta zero, latched cursor) |
| Changed-detail manifest referencing otherwise valid old bytes | OPEN (M05) |
| All-deleted compaction | OPEN (M06) |
| Old cursor with a new PIT | OPEN (Q07/T03 phase-4 equivalents) |
