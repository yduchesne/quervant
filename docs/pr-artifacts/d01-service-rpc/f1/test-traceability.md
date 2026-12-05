# D01-F1 test traceability

| Invariant | RF | Case | Test symbol | Topology | Status | Observed assertion |
|---|---|---|---|---|---|---|
| F-I01 | RF01 | F1-C01 | `f1_c01_valid_transcript_yields_end_only_after_clean_eof` | unit (scripted production reader) | PASS | 4 events, End only after EOF, Complete, source dropped, fused twice |
| F-I01 | RF01 | F1-C02 | `f1_c02_eof_at_every_prefix_is_a_transcript_failure` | unit | PASS | immediate/after-start/after-sample1/all-samples EOF -> Transcript, no End |
| F-I01 | RF01 | F1-C03 | `f1_c03_wrong_request_id_at_every_position_is_rejected` | unit | PASS | wrong/short/zero id on Start/Sample/End rejected |
| F-I01 | RF01 | F1-C04 | `f1_c04_start_position_and_presence_violations` | unit | PASS | seq1, sample-first, absent oneof, unknown-only all rejected |
| F-I01 | RF01 | F1-C05 | `f1_c05_duplicate_start_and_premature_sample_zero` | unit | PASS | duplicate Start and seq0 after Start rejected |
| F-I01 | RF01 | F1-C06 | `f1_c06_gap_duplicate_and_out_of_order_samples` | unit | PASS | gap/duplicate/out-of-order rejected at the frame |
| F-I01 | RF01 | F1-C07 | `f1_c07_end_before_required_samples_is_rejected` | unit | PASS | early End and extra Sample rejected |
| F-I01 | RF01 | F1-C08 | `f1_c08_sample_length_and_byte_rule` | unit | PASS | length 0/2/4, wrong first/middle/last byte, missing oneof rejected |
| F-I01 | RF01 | F1-C09 | `f1_c09_end_sequence_count_and_payload` | unit | PASS | End seq/count/payload mutants and missing oneof rejected |
| F-I01 | RF01 | F1-C10 | `f1_c10_extra_frame_after_end_is_rejected` | unit | PASS | extra Sample/End/Start after End withholds End |
| F-I01 | RF01 | F1-C11 | `f1_c11_bare_status_after_end_is_transport_and_hides_message` | unit | PASS | Transport(Status(Unavailable)), sentinel text absent |
| F-I01 | RF01 | F1-C12 | `f1_c12_typed_status_after_end_requires_exact_correlation` | unit | PASS | typed Remote with exact id; malformed/foreign -> Reply |
| F-I01 | RF01 | F1-C13 | `f1_c13_embedded_negotiation_presence_and_validity` | unit | PASS | absent negotiation -> Transcript; invalid reply -> Reply |
| F-I01 | RF01 | F1-C14 | `f1_c14_start_shape_must_match_the_request_exactly` | unit | PASS | count/bytes/interval/out-of-advertised rejected |
| F-I01 | RF01 | F1-C15 | `f1_c15_lowered_advertised_bounds_reject_the_shape` | unit | PASS | each lowered advertised bound rejected independently |
| F-I06 | RF06 | F1-C16 | `f1_c16_probe_success_requires_capability_two_explicitly_required` | unit | PASS | cap2 omitted -> Reply, no Start |
| F-I06 | RF06 | F1-C17 | `f1_c17_optional_only_capability_two_is_rejected_even_if_enabled` | unit | PASS | optional-only cap2 -> Reply |
| F-I06 | RF06 | F1-C18 | `f1_c18_required_capability_two_must_also_be_advertised_and_enabled` | unit | PASS | cap2 not advertised, and unknown enabled capability -> Reply |
| F-I02 | RF02 | F1-C19 | `f1_c19_expired_deadline_wins_over_ready_data` | unit (paused time) | PASS | already expired/equality/past -> Deadline with zero source polls |
| F-I02 | RF02 | F1-C20 | `f1_c20_sample_at_deadline_is_not_delivered` | unit (paused time) | PASS | at-deadline sample withheld; one tick before succeeds |
| F-I02 | RF02 | F1-C21 | `f1_c21_end_withheld_when_eof_arrives_at_the_deadline` | unit (paused time) | PASS | End withheld, Deadline, Failed |
| F-I02 | RF02 | F1-C22 | `f1_c22_all_frames_ready_before_expiry_is_still_deadline` | unit (paused time) | PASS | ready End+EOF after expiry -> Deadline, no late success |
| F-I02 | RF02 | F1-C23 | `f1_c23_deadline_helper_semantics` | unit (paused time) | PASS | ready-before ok; expired not polled; gated ready/error at equality -> Deadline |
| F-I02 | RF02 | F1-C24 | `f1_c24_cancelled_pending_read_reports_closed_not_eof` | unit | PASS | Polled pending read dropped -> one Closed, not complete; deadline precedence variant |
| F-I02 | RF02 | F1-C25 | `f1_c25_unpolled_drop_preserves_source_and_completion_is_fused` | unit | PASS | unpolled drop harmless; Complete stays fused after deadline |
| F-I05 | RF05 | F1-E01 | `f1_e01 is split: call_timeout_bounds_and_local_provenance; f1_n03` | unit + real process | PASS | zero/>12s caller budget -> LocalValidation(InvalidRequest), as_service_error None, zero dispatch |
| F-I05 | RF05 | F1-E02 | `f1_e02_early_and_correlated_invalid_request` | unit | PASS | code1 empty-id early only; exact id accepted both phases |
| F-I05 | RF05 | F1-E03 | `f1_e03_auth_codes_are_early_only_and_uncorrelated` | unit | PASS | codes 2/3 empty-id early only; correlated or post-start rejected |
| F-I05 | RF05 | F1-E04 | `f1_e04_post_envelope_codes_require_exact_correlation` | unit | PASS | codes 4-11 require exact id; empty id rejected in both phases |
| F-I05 | RF05 | F1-E05 | `f1_e05_incomplete_stream_is_client_local_only` | unit | PASS | code12 never accepted as remote; all 12 mappings retained |
| F-I05 | RF05 | F1-E06 | `f1_e06_malformed_details_are_never_remote` | unit | PASS | zero/unknown/truncated/oversize/mismatch/wrong-length all rejected |
| F-I05 | RF05 | F1-E07 | `f1_e07_bare_transport_status_and_fixed_display` | unit | PASS | empty detail -> Transport; fixed text |
| F-I05 | RF05 | F1-E08 | `f1_e08_early_status_only_before_a_validated_start` | unit | PASS | codes 1/2/3 early accepted; same status after Start -> Reply |
| F-I05 | RF05 | F1-E09 | `f1_n04_authentication_precedes_application_metadata_extraction` | real process + source audit | PASS | forbidden actor with malformed/duplicate grpc-timeout -> Forbidden; authorized -> typed invalid or framework rejection; zero dispatch |
| F-I05 | RF05 | F1-E10 | `f1_s07_poisoned_registration_fails_with_the_validated_id` | unit | PASS | post-envelope lifecycle failure carries exact validated id; no spawn/dispatch |
| F-I06 | RF06 | F1-V01 | `f1_v01_valid_negotiate_and_probe_replies_are_accepted` | unit | PASS | both methods accepted; advertised unknown stays unenabled |
| F-I06 | RF06 | F1-V02 | `f1_v02_message_ceiling_is_exactly_16384` | unit | PASS | 0/1/16383/16385/MAX rejected, 16384 accepted; other limits retained |
| F-I06 | RF06 | F1-V03 | `f1_v03_reply_field_and_list_invariants` | unit | PASS | 13 field/list mutants rejected |
| F-I06 | RF06 | F1-V04 | `f1_v04_probe_reply_requires_required_and_enabled_capability_two` | unit | PASS | omitted/optional-only rejected; correct accepted; bare Negotiate valid |
| F-I06 | RF06 | F1-V05 | `f1_v05_advertised_timeout_must_cover_the_body_budget` | unit | PASS | exact budget ok; one-less rejected for both methods |
| F-I03 | RF03 | F1-S01 | `f1_s01_both_drains_before_the_deadline_succeed` | unit (paused time) | PASS | Ok only with both drains proven |
| F-I03 | RF03 | F1-S02 | `f1_s02_transport_that_never_drains_hits_the_drain_timeout` | unit (paused time) | PASS | pending transport -> DrainTimeout |
| F-I03 | RF03 | F1-S03 | `f1_s03_one_budget_covers_transport_and_tracker` | unit (paused time) | PASS | 4s+6s at one 5s deadline -> DrainTimeout; 2s+2s -> Ok |
| F-I03 | RF03 | F1-S04 | `f1_s04_ready_at_exactly_the_deadline_is_still_a_timeout` | unit (paused time) | PASS | transport/tracker ready at equality -> DrainTimeout |
| F-I03 | RF03 | F1-S05 | `f1_s05_transport_failure_and_unexpected_exit_are_not_success` | unit (paused time) | PASS | transport Err -> Transport; unexpected Ok -> Transport; timeout precedence |
| F-I03 | RF03 | F1-S06 | `f1_s06_unprovable_lifecycle_is_a_lifecycle_failure; f1_s06_poisoned_lifecycle_fails_closed` | unit | PASS | close/tracker failure -> Lifecycle; poisoned lock cancels admission and never reports Ok |
| F-I03 | RF03 | F1-S07 | `f1_s07_poisoned_registration_fails_with_the_validated_id` | unit | PASS | exact id, no spawn, permits released |
| F-I03 | RF03 | F1-S08 | `f1_s08_guard_drop_closes_admission_and_drains_active_work` | unit | PASS | guard drop refuses new registration and drains a live producer within the bound |
| F-I03 | RF03 | F1-S09 | `f1_n01_stalled_flow_control_shutdown_is_bounded_and_typed; n16_*` | real process | PASS | typed outcome, bounded elapsed, zero active work/producers, no End on resume, exact pid reaped |
| F-I03 | RF03 | F1-S10 | `f1_s10_frame_stream_fuses_and_drops_the_source_on_terminal` | unit | PASS | clean EOF, error and oversized all release the source and fuse; aggregates exact |
| F-I04 | RF04 | F1-T01 | `f1_t01_valid_generated_material_prepares_a_server` | public contract (runtime PKI) | PASS | prepared server, zero stats, redacted Debug, matching client config |
| F-I04 | RF04 | F1-T02 | `f1_t02_malformed_certificate_der_fails_preparation` | public contract | PASS | armor-valid/invalid-DER cert -> StartupError::Tls |
| F-I04 | RF04 | F1-T03 | `f1_t03_malformed_root_or_key_fails_preparation` | public contract | PASS | malformed root and malformed key -> Tls |
| F-I04 | RF04 | F1-T04 | `f1_t04_mismatched_key_pair_fails_preparation` | public contract | PASS | valid non-matching key -> Tls |
| F-I04 | RF04 | F1-T05 | `f1_t05_structural_and_config_failures_are_unchanged` | public contract | PASS | structural/config contracts retained |
| F-I04 | RF04 | F1-T06 | `n01; n02; n04` | real process | PASS | preparation before bind; wrong/missing/expired identity, CA and SAN fail with zero dispatch |
| F-I07 | RF07 | F1-L01 | `f1_n05_production_trace_events_are_exact_and_secret_free` | real process + test collector | PASS | exactly one admitted unary event: method/role1/outcome ok/request_id 71.. |
| F-I07 | RF07 | F1-L02 | `f1_n05_production_trace_events_are_exact_and_secret_free` | real process + test collector | PASS | exactly two events for 72..; eof, samples 2, payload 6 |
| F-I07 | RF07 | F1-L03 | `f1_n05_production_trace_events_are_exact_and_secret_free` | real process + test collector | PASS | exactly one terminal event for 73.., outcome dropped/error, never eof |
| F-I07 | RF07 | F1-L04 | `f1_n05_production_trace_events_are_exact_and_secret_free; n19_*` | real process | PASS | allowed field names only; no marker/key/PEM/DER/fingerprint/principal; no overflow |
| F-I08 | RF08 | F1-A01 | `f1_a01_every_role_method_pair_is_explicit` | unit | PASS | 10 independent role/method rows |
| F-I08 | RF08 | F1-A02 | `source audit + n03` | source audit + real process | PASS | no `_method`, no wildcard in admission::role_allows; real denied roles unchanged |
| F-I05 | RF05 | F1-N03 | `f1_n03_local_validation_is_never_reported_as_remote` | real process | PASS | LocalValidation for id/timeout/shape with zero dispatch; verified Remote code5; one new dispatch for a valid call |
| F-I02/I08 | RF02/RF07 | F1-N02 | `f1_n02_cancelled_polled_read_is_reported_and_released` | real process | PASS | pending read cancelled -> Closed once, not complete; server cancels and releases |
| F-I09 | I01/I09/I10 | QF01-QF06 | `see commands.md` | local terminal | PASS | frozen paths/lock/graphs unchanged; coverage 95.55%; scope FULL accepted |

All rows executed at source `342c2f229e3501c5597e5d32bc602a9e7bec5ceb` under Rust 1.98.1.

## Superseded historical D01 claims

The original D01 report claimed U26/U27/U28/U30 and N19 as passed. Those rows were
PARTIAL/VACUOUS: the cited contract test only constructed and formatted errors, never drove a
reader, and N19 only performed negative string checks with no subscriber installed. The F1
rows above supersede them with real production-reader oracles and captured production events.
Historical receipts were not rewritten.
