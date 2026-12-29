#!/usr/bin/env bash
#
# D04 fail-closed real-RustFS runner.
#
# Runs the D04-A conditional-update suite and the D04-B provider-enforced
# credential-isolation suite against a complete externally supplied
# QUERVANT_RUSTFS_* configuration without owning or deleting that service.
# Otherwise the current default owned mode uses the D06-PRE-A0 supervised
# read-only RustFS provider and capped worker; the legacy opt-in mode
# (QUERVANT_FIXTURE_LEGACY_EXTERNAL=1) preserves the digest-pinned RustFS 1.0.7
# compose fixture under a unique project with only its own project/volume
# removed. Missing infrastructure or a failed test is a non-zero failure,
# never a SKIP-success.
#
# The complete run additionally executes the D04-F core external-publication
# preparation suite, the D04-G1 durable publication metadata suite and the
# affected standalone remote suite against the same service, serially. Before a
# Distributed target the pinned vendored protoc is resolved and checked, so a
# missing or mismatched toolchain is a non-zero failure.
#
# Usage:
#   tests/rustfs/run-d04.sh                    complete D04 acceptance
#   tests/rustfs/run-d04.sh --credential-smoke D04-B r01 only (development)
#   tests/rustfs/run-d04.sh --credential-boundary-smoke D04-B R6 then R7
#   tests/rustfs/run-d04.sh --core-preparation-smoke D04-F r01 only (development)
#   tests/rustfs/run-d04.sh --metadata-smoke   D04-G1 R1 only (development)
#   tests/rustfs/run-d04.sh --standalone-counter-regression PERF-07-E/F/H totals only
#   tests/rustfs/run-d04.sh --publication      D04-P2/D04-I etcd+RustFS authority initialization
#   tests/rustfs/run-d04.sh --publication-smoke D04-I R2 integration smoke only
#   tests/rustfs/run-d04.sh --authority-smoke   D05-E R1 publication-service smoke only
#   tests/rustfs/run-d04.sh --authority-rpc-smoke D05-E2 T7 Authority RPC smoke only
#   tests/rustfs/run-d04.sh --reader-smoke      D05-C R01, R05b, R07-R11 and D05-D T7-T8
#   tests/rustfs/run-d04.sh --writer-smoke      D05-F R01 writer acceptance only
#   tests/rustfs/run-d04.sh --writer-f2-smoke   D05-F2 publication/writer acceptance only
#   tests/rustfs/run-d04.sh --lifecycle-smoke   D05-G real lifecycle RPC smoke
#   tests/rustfs/run-d04.sh --host-smoke        D05-G2 focused host supervisor/lease/resource and stalled control-channel recovery smoke
#   tests/rustfs/run-d04.sh --active-smoke      D05-H focused format-1 Active publication and reader/writer smoke
#   tests/rustfs/run-d04.sh --activation-evidence-smoke D05-H2 focused real R1 activation evidence smoke
#   tests/rustfs/run-d04.sh --lifecycle-integration-smoke D05-I R01 lifecycle integration smoke only
set -euo pipefail

readonly SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
readonly COMPOSE_FILE="${SCRIPT_DIR}/compose.yaml"
if [[ "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" && -z "${QUERVANT_FIXTURE_ACTIVE:-}" ]]; then
  supplied_marker=0
  for supplied_var in QUERVANT_RUSTFS_ENDPOINT QUERVANT_RUSTFS_REGION QUERVANT_RUSTFS_BUCKET QUERVANT_RUSTFS_ACCESS_KEY QUERVANT_RUSTFS_SECRET_KEY RUSTFS_ACCESS_KEY RUSTFS_SECRET_KEY; do
    if [[ -n "${!supplied_var:-}" ]]; then supplied_marker=1; fi
  done
  exec env QUERVANT_FIXTURE_EXTERNAL_SUPPLIED="$supplied_marker" \
    python3 "${REPO_ROOT}/tests/fixture/supervisor.py" exec --profile rustfs -- \
    bash "${BASH_SOURCE[0]}" "$@"
fi
readonly CONDITIONAL_TARGET="d04_conditional_rustfs"
readonly PUBLICATION_TARGET="publication_etcd_rustfs"
# D04-G2 real cases live inside the crate: the sealed publication caller can only
# be minted from a verified D01 principal, which the external integration-test
# crate cannot construct. The runner selects them from the lib test binary under
# the same owned service setup.
readonly -a PUBLICATION_G2_LIB_TESTS=(
  publication_g2_real_r01_publishes_two_generations_on_real_services
  publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas
  publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations
  publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas
  publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances
  publication_g2_real_r06_publication_before_begin_preserves_the_winner
  publication_g2_real_r07_post_barrier_faults_never_reset_and_resume
  publication_g2_real_r08_closed_phases_refuse_and_resume
  publication_g2_real_r09_begin_and_finish_acknowledgment_loss
  publication_g2_real_r10_reconcile_acknowledgment_loss
  publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas
  publication_g2_real_r12_reconciling_requires_exact_recovering_authority
)
readonly -a PUBLICATION_I_REAL_LIB_TESTS=(
  publication_i_real_r01_initial_domains_precede_grants
  publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views
  publication_i_real_r03_single_winner_per_base_in_both_legal_orders
  publication_i_real_r04_ambiguous_submission_reconciles_exact_history
  publication_i_real_r05_failover_resumes_exact_recovery_operation
  publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly
)
readonly PUBLICATION_I_SMOKE_TEST="control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views"
readonly -a PUBLICATION_SERVICE_REAL_LIB_TESTS=(
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r1_publishes_and_historically_reconciles
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r2_refuses_before_any_dispatch_or_cas
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r3_uncertainty_conflict_and_corrupt_history
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r4_exclusive_turn_and_due_renewal
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition
)
readonly PUBLICATION_SERVICE_SMOKE_TEST="control::tests::publication_g2_real::publication_service_real::publication_service_real_r1_publishes_and_historically_reconciles"
readonly -a AUTHORITY_RPC_REAL_LIB_TESTS=(
  control::tests::publication_g2::authority_rpc_real::authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile
)
readonly -a LIFECYCLE_REAL_LIB_TESTS=(
  control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement
  control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release
  control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds
)
readonly -a HOST_REAL_LIB_TESTS=(
  host::tests_real::host_real_r01_node_reader_empty_commit_and_probe
  host::tests_real::host_real_r02_root_contention_proof_loss_and_successor
  host::tests_real::host_real_r03_revocation_closes_admission_and_releases_owned_cleanup
  host::tests_real::host_real_r04_coordinator_restart_requires_fresh_probes
  host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection
  host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry
  host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry
  host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine
  host::tests_real::host_real_r07_wrong_scoped_credentials_fail_activation_and_matching_control_succeeds
  host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement
  host::tests_real::host_real_r09_live_in_flight_bound_and_recovery
  host::tests_real::host_real_r10_supervisor_worker_completion_and_panic
  control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation
  host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active
  host::tests_real::integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity
  host::tests_real::integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity
  host::tests_real::integration_i::integration_i_real_r04_failover_node_loss_restart
  host::tests_real::integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery
  host::tests_real::integration_i::integration_i_real_r06_outages_cancellation_cleanup
)
readonly -a LIFECYCLE_INTEGRATION_REAL_LIB_TESTS=(
  host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active
  host::tests_real::integration_i::integration_i_real_r02_pinned_reader_replacement_and_capacity
  host::tests_real::integration_i::integration_i_real_r03_fenced_writer_handoff_and_ambiguity
  host::tests_real::integration_i::integration_i_real_r04_failover_node_loss_restart
  host::tests_real::integration_i::integration_i_real_r05_stale_reports_assignment_and_recovery
  host::tests_real::integration_i::integration_i_real_r06_outages_cancellation_cleanup
)
readonly LIFECYCLE_INTEGRATION_SMOKE_TEST="host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active"
readonly -a ACTIVATION_EVIDENCE_REAL_LIB_TESTS=(
  host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes
  host::tests_real::activation_real_r2_degraded_reader_and_missing_role_exact_work
  host::tests_real::activation_real_r3_parked_probe_and_real_denial_refuses
)
readonly ACTIVATION_EVIDENCE_SMOKE_TEST="host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes"
readonly -a ACTIVATION_TRANSITION_REAL_LIB_TESTS=(
  host::tests_real::activation_transition_real_r1_trusted_host_instruction_empty_and_committed
  host::tests_real::activation_transition_real_r2_host_instruction_degraded_reader
  host::tests_real::activation_transition_real_r3_missing_role_refusal
  host::tests_real::activation_transition_real_r4_first_last_domain_mutations_and_positive_control
  host::tests_real::activation_transition_real_r5_revocation_blocks_activation
  host::tests_real::activation_transition_real_r6_leader_lease_loss_blocks_activation
  host::tests_real::activation_transition_real_r7_race_lost_ack_replay_conflict_and_noop
  host::tests_real::activation_transition_real_r8_d04_publication_history_transfer_and_recovery
)
readonly -a HOST_SMOKE_TESTS=(
  host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection
  host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry
  host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry
  host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine
  host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement
  host::tests_real::host_real_r09_live_in_flight_bound_and_recovery
  host::tests_real::host_real_r10_supervisor_worker_completion_and_panic
  control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation
)
readonly HOST_PROCESS_TARGET="host_process"
readonly -a HOST_PROCESS_TESTS=(
  host_process_r01_binaries_env_credentials_and_root_contention
)
readonly -a READER_REAL_LIB_TESTS=(
  reader_real_r01_empty_first_commit_actual_docs
  reader_real_r02_exact_cold_wrong_manifest_generation
  reader_real_r03_owner_only_and_divergent_equal_generation
  reader_real_r04_interrupted_bootstrap_and_stale_completion
  reader_real_r05_pins_overlap_and_full_capacity_rollover
  reader_real_r05b_two_slot_overlap_and_private_parents
  reader_real_r06_closed_gate_lost_enrollment_and_drain
  reader_real_r07_provisioning_refuses_then_first_commit_opens
  reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss
  reader_real_r09_foreign_desire_cannot_fence_local_reader
  reader_real_r10_reopened_recovery_gate_reuses_reader_and_document
  reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub
  reader_report_real_t7_empty_first_commit_and_stable_replay
  reader_report_real_t8_stale_identity_and_divergent_pointer
  reader_report_real_t9_drain_cleanup_and_lease_loss
  placement_real_d2_guarded_drain_uses_real_owner_and_authority
  placement_real_d2_p3_committed_replacement_uses_fresh_authority
  placement_real_d2_release_requires_settled_owner
  placement_real_d2_target_two_owners_and_probes
  placement_real_d2_assignment_revision_reassignment_requires_exact_owner
  placement_real_d2_lost_incarnation_is_not_selected
  placement_real_d2_duplicate_domain_rejects_new_placement
  placement_real_d2_distinct_domain_admits_new_placement
  placement_real_d2_revocation_between_probe_and_cas_conflicts
  placement_real_d2_leader_lease_loss_and_failover_recover
  placement_real_d2_majority_quorum_loss_never_commits
)
readonly -a READER_SMOKE_TESTS=(
  local::reader_real::reader_real_r01_empty_first_commit_actual_docs
  local::reader_real::reader_real_r05b_two_slot_overlap_and_private_parents
  local::reader_real::reader_real_r07_provisioning_refuses_then_first_commit_opens
  local::reader_real::reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss
  local::reader_real::reader_real_r09_foreign_desire_cannot_fence_local_reader
  local::reader_real::reader_real_r10_reopened_recovery_gate_reuses_reader_and_document
  local::reader_real::reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub
  local::reader_real::reader_report_real_t7_empty_first_commit_and_stable_replay
  local::reader_real::reader_report_real_t8_stale_identity_and_divergent_pointer
)
readonly -a WRITER_REAL_LIB_TESTS=(
  writer_real_r01_empty_install_cold_open_and_healthy_reconcile
  writer_real_r02_committed_open_restores_documents_and_mutation_state
  writer_real_r03_denied_allocation_install_and_single_evidence_refusals
  writer_real_r04_parked_get_gate_change_discards_and_cleans
  writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup
  writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans
  writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base
)
readonly -a WRITER_F2_REAL_LIB_TESTS=(
  writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet
  writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout
  writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms
  writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms
  writer_real_f2_r12_takeover_owner_change_and_recovery_handoff
  writer_real_f2_r13_materialization_limit_and_same_shard_serialization
  writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine
  writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state
)
readonly WRITER_F2_SMOKE_TESTS=(
  local::writer_real::writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet
  local::writer_real::writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout
  local::writer_real::writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms
  local::writer_real::writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms
  local::writer_real::writer_real_f2_r12_takeover_owner_change_and_recovery_handoff
  local::writer_real::writer_real_f2_r13_materialization_limit_and_same_shard_serialization
  local::writer_real::writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine
  local::writer_real::writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state
)
readonly -a WRITER_SMOKE_TESTS=(
  local::writer_real::writer_real_r01_empty_install_cold_open_and_healthy_reconcile
  local::writer_real::writer_real_r02_committed_open_restores_documents_and_mutation_state
  local::writer_real::writer_real_r03_denied_allocation_install_and_single_evidence_refusals
  local::writer_real::writer_real_r04_parked_get_gate_change_discards_and_cleans
  local::writer_real::writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup
  local::writer_real::writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans
  local::writer_real::writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base
)
readonly -a PUBLICATION_TESTS=(
  publication_initialization_creates_exact_authority_on_real_services
  publication_initialization_never_overwrites_invalid_authority
  publication_initialization_reconciles_a_lost_create_acknowledgment
  publication_initialization_resumes_after_crash_between_create_and_progress
  publication_initialization_rejects_unadmitted_real_services
  publication_initialization_overlaps_on_real_services
  publication_initialization_preserves_partial_domains_on_real_services
  publication_initialization_rejects_bad_domains_on_real_services
  publication_finish_checks_complete_authority_on_real_services
  publication_grant_allocation_is_cross_store_safe_on_real_services
  publication_owner_installation_is_cross_store_safe_on_real_services
  publication_owner_installation_cas_order_preserves_final_owner_on_real_services
  publication_owner_installation_stale_grant_and_leadership_rejects_on_real_services
  publication_owner_installation_lost_ack_is_reconciled_once_on_real_services
  active_real_owner_transfer_publication_and_history
)
readonly ACTIVE_PUBLICATION_TARGET_TEST="active_real_owner_transfer_publication_and_history"
readonly -a ACTIVE_REAL_LIB_TESTS=(
  control::tests::publication_g2_real::active_real_publication_recovery_barrier
  local::reader_real::active_real_reader_writer_observation
)
readonly CREDENTIAL_TARGET="d04_credentials_rustfs"
readonly METADATA_TARGET="publication_metadata_rustfs"
readonly -a METADATA_TESTS=(
  metadata_real_r01_creates_exact_intent_and_history_on_real_services
  metadata_real_r02_lost_create_acknowledgment_is_confirmed_on_real_services
  metadata_real_r03_preserves_and_reconciles_seeded_states_on_real_services
  metadata_real_r04_required_metadata_fails_closed_on_real_services
)
readonly CORE_PREPARATION_TARGET="d04_external_publication"
readonly STANDALONE_REMOTE_TARGET="pr13_remote"
readonly STANDALONE_COUNTER_TARGET="pr15g_b_rustfs"
readonly -a STANDALONE_COUNTER_TESTS=(
  gb_r01_real_rustfs_cold_bootstrap_selected_access
  perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection
  perf07b_rf01_real_rustfs_lexical_cold_and_warm
  perf07c_rf01_real_rustfs_effective_live_pit_mutations
  perf07d_rf01_real_rustfs_demand_cold_and_pit
  perf07e_rf01_real_rustfs_postings_detail_lifecycle
  perf07f_rf01_real_rustfs_bounded_execution_lifecycle
  perf07h_rf01_real_rustfs_sort_bound_lifecycle
)
readonly -a CONDITIONAL_TESTS=(
  r01_versioned_read_uses_one_get_and_no_head
  r02_tokens_are_namespace_and_key_bound_and_stale_tokens_fail
  r03_strict_create_has_one_winner_sequentially_and_under_contention
  r04_real_contention_has_one_winner_and_rejects_stale_tokens
  r05_unknown_outcomes_and_cancellation_are_not_reconciled
  r06_truncated_and_invalid_etag_reads_fail_closed
)
readonly -a CREDENTIAL_TESTS=(
  r01_authority_pointer_and_absence
  r02_authority_immutable_metadata
  r03_writer_immutable_data
  r04_scope_isolation
  r05_absent_versus_denied_reads
  r06_iam_administration_denied
  r07_bypass_routes_denied
)
readonly -a CORE_PREPARATION_TESTS=(
  real::r01_verification_and_exact_reopen_on_real_services
  real::r02_two_candidates_are_distinct_and_authority_untouched_on_real_services
)
readonly -a STANDALONE_REMOTE_TESTS=(
  real::a3_r01_split_postings_rustfs_cold_reopen
  real::rustfs_write_cold_open_query_and_restart
  real::rustfs_ranged_segment_transfer_matches_whole
  real::rustfs_stale_writer_cannot_overwrite_current
  real::a5_r01_adaptive_postings_rustfs_cold_reopen
)
readonly CORE_SMOKE_FILTER="real::r01_verification_and_exact_reopen_on_real_services"
readonly METADATA_SMOKE_FILTER="metadata_real_r01_creates_exact_intent_and_history_on_real_services"
readonly SMOKE_FILTER="r01_authority_pointer_and_absence"
readonly IAM_FILTER="r06_iam_administration_denied"
readonly BYPASS_FILTER="r07_bypass_routes_denied"

log() { printf '[rustfs-d04] %s\n' "$*"; }
fixture_supervised=0
fixture_env_file=""
fixture_owner_token=""
fixture_provider_reused=0
fixture_phase() {
  local label="$1"
  if [[ "${fixture_supervised:-0}" != "1" ]]; then
    return 0
  fi
  python3 "${REPO_ROOT}/tests/fixture/supervisor.py" phase \
    --capability "${QUERVANT_FIXTURE_CAPABILITY}" --label "$label"
}
fixture_guarded_command() {
  if [[ "${fixture_supervised:-0}" == "1" ]]; then
    python3 "${REPO_ROOT}/tests/fixture/supervisor.py" guarded \
      --capability "${QUERVANT_FIXTURE_CAPABILITY}" -- "$@"
  else
    "$@"
  fi
}
result_outcome="UNSET"
result_reason="UNSET"
result_exit=0
case_log=""
case_log_identity=""
recovered_case_log=""
recovered_case_log_identity=""
capture_file=""
capture_file_identity=""
capture_output=""
capture_child_status=0
capture_filter_failed=0
captured_listing=""
expected_execution_cases=""
discovered_target_key=""
discovered_target_listing=""
artifact_dir=""
standalone_artifact_dir=""
standalone_artifact_identity=""
readiness_config=""
readiness_config_identity=""
owned_project=0
runtime=""
project=""
case_log_overflow=0
setup_failure_code=""
setup_cleanup_failed=0
readonly CASE_LOG_MAX_BYTES=65536
readonly CAPTURE_MAX_BYTES=1048576

record_case() {
  local case_id="$1" status="$2" error_code="${3:-}" source="$4" context="${5:-}"
  [[ -n "$case_log" ]] || return 0
  local line existing
  line="$(printf '%s\t%s\t%s\t%s\t%s\n' \
    "$case_id" "$status" "$error_code" "$source" "$context")"
  existing="$(wc -c < "$case_log" 2>/dev/null || printf '65536')"
  if [[ "$existing" =~ ^[0-9]+$ ]] && (( existing + ${#line} > CASE_LOG_MAX_BYTES )); then
    case_log_overflow=1
    printf '[rustfs-d04] ERROR: private case evidence exceeds its byte bound\n' >&2
    return 0
  fi
  printf '%s\n' "$line" >> "$case_log"
}
result_failure() {
  local kind="$1" reason="$2" code="$3"
  result_outcome="$kind"
  result_reason="$reason"
  result_exit="$code"
  exit "$code"
}
fail() {
  printf '[rustfs-d04] ERROR: %s\n' "$*" >&2
  if [[ "$result_outcome" == "UNSET" ]]; then
    result_outcome="UNKNOWN"
    result_reason="${RESULT_REASON:-UNCLASSIFIED_FAILURE}"
    result_exit=1
  fi
  exit "${result_exit:-1}"
}
test_fail() {
  local reason="$1"
  shift
  if [[ ! -s "$case_log" ]]; then
    record_case "execution_proof" NOT_RUN "$reason" "tests/rustfs/run-d04.sh" \
      "runner failed before recording a case"
  fi
  result_outcome="TEST_FAILURE"
  result_reason="$reason"
  result_exit=1
  fail "$@"
}
unknown_fail() {
  local reason="$1" code="$2"
  shift 2
  if [[ "$code" -lt 1 || "$code" -gt 123 ]]; then
    printf '[rustfs-d04] ERROR: %s\n' "$*" >&2
    result_outcome="UNKNOWN"
    result_reason="ABNORMAL_CHILD_EXIT"
    result_exit=3
    exit 3
  fi
  result_outcome="UNKNOWN"
  result_reason="$reason"
  result_exit="$code"
  fail "$@"
}
env_fail() {
  printf '[rustfs-d04] ERROR: %s\n' "$*" >&2
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="${RESULT_REASON:-ENVIRONMENT_PREREQUISITE}"
  result_exit=2
  exit 2
}
usage_fail() {
  printf '[rustfs-d04] ERROR: %s\n' "$*" >&2
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="INVALID_USAGE"
  result_exit=2
  exit 2
}
pass_exit() {
  result_outcome="PASS"
  result_reason="${1:-PASSED}"
  result_exit=0
  exit 0
}
setup_allocation_failed() {
  local code="$1" message="$2" status="${3:-1}"
  setup_failure_code="$code"
  printf '[rustfs-d04] ERROR: %s\n' "$message" >&2
  if ! [[ "$status" =~ ^[0-9]+$ ]] || [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
    result_outcome="UNSET"
    result_reason="UNSET"
    result_exit=0
    exit "${status:-1}"
  fi
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="$code"
  result_exit=2
  exit 2
}
setup_identity_failed() {
  local code="$1" outcome="$2" reason="$3" exit_code="$4" message="$5"
  setup_failure_code="$code"
  setup_cleanup_failed=1
  printf '[rustfs-d04] ERROR: %s\n' "$message" >&2
  result_outcome="$outcome"
  result_reason="$reason"
  result_exit="$exit_code"
  exit "$exit_code"
}
remove_owned_temp_file() {
  local path="$1" identity="$2"
  [[ -n "$path" && -n "$identity" ]] || return 0
  python3 "${REPO_ROOT}/tests/qa/run_artifact.py" remove-owned \
    --path "$path" --identity "$identity"
}
remove_owned_temp_dir() {
  local path="$1" identity="$2"
  [[ -n "$path" && -n "$identity" ]] || return 0
  python3 "${REPO_ROOT}/tests/qa/run_artifact.py" remove-owned-directory \
    --path "$path" --identity "$identity"
}
cleanup_artifact_temp() {
  local status=0
  if [[ -n "$capture_file" && -n "$capture_file_identity" ]]; then
    remove_owned_temp_file "$capture_file" "$capture_file_identity" || status=1
  fi
  if [[ -n "$recovered_case_log" && -n "$recovered_case_log_identity" ]]; then
    remove_owned_temp_file "$recovered_case_log" "$recovered_case_log_identity" || status=1
  fi
  if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
    remove_owned_temp_file "$case_log" "$case_log_identity" || status=1
  fi
  if [[ -n "$standalone_artifact_dir" && -n "$standalone_artifact_identity" ]]; then
    remove_owned_temp_dir "$standalone_artifact_dir" "$standalone_artifact_identity" || status=1
  fi
  return "$status"
}
cleanup() {
  local cleanup_status=0
  if [[ -n "$readiness_config" && -n "$readiness_config_identity" ]]; then
    remove_owned_temp_file "$readiness_config" "$readiness_config_identity" || cleanup_status=1
  fi
  if [[ "$fixture_supervised" == "1" ]]; then
    if [[ -n "$fixture_owner_token" ]]; then
      if ! python3 "${REPO_ROOT}/tests/fixture/supervisor.py" stop \
        --capability "${QUERVANT_FIXTURE_CAPABILITY}" --owner-token "$fixture_owner_token"; then
        cleanup_status=1
      fi
    fi
    if [[ -n "$fixture_env_file" ]]; then
      rm -f "${fixture_env_file}" || cleanup_status=1
      [[ ! -e "${fixture_env_file}" && ! -L "${fixture_env_file}" ]] || cleanup_status=1
    fi
    if [[ "${fixture_provider_reused:-0}" != "1" ]]; then
      if ! python3 "${REPO_ROOT}/tests/fixture/supervisor.py" verify-cleanup \
        --capability "${QUERVANT_FIXTURE_CAPABILITY}"; then
        cleanup_status=1
      fi
    fi
  elif [[ "$owned_project" == "1" && -n "$runtime" && -n "$project" ]]; then
    log "stopping and removing only the owned RustFS project ${project}"
    if ! "$runtime" compose -p "$project" -f "$COMPOSE_FILE" down -v --remove-orphans >/dev/null 2>&1; then
      printf '[rustfs-d04] ERROR: owned RustFS fixture teardown failed\n' >&2
      cleanup_status=1
    fi
  fi
  return "$cleanup_status"
}
# cleanup is invoked from finish_exit (sanitized result protocol)
finish_exit() {
  local status=$?
  trap - EXIT
  set +e
  local cleanup_status=0
  if declare -F cleanup >/dev/null 2>&1; then
    cleanup || cleanup_status=$?
  fi
  if [[ -n "$capture_file" && -n "$capture_file_identity" ]]; then
    remove_owned_temp_file "$capture_file" "$capture_file_identity" || cleanup_status=1
  fi
  if [[ "${setup_cleanup_failed:-0}" -ne 0 ]]; then
    cleanup_status=1
  fi
  local outcome="${result_outcome:-UNSET}"
  local reason="${result_reason:-UNSET}"
  local exit_code="${result_exit:-$status}"
  if [[ "$outcome" == "UNSET" ]]; then
    if [[ "$status" -eq 0 ]]; then
      outcome="UNKNOWN"
      reason="UNMARKED_SUCCESS"
      exit_code=3
    elif [[ "$status" -ge 1 && "$status" -le 123 ]]; then
      outcome="UNKNOWN"
      reason="UNCLASSIFIED_FAILURE"
      exit_code="$status"
    else
      outcome="UNKNOWN"
      reason="ABNORMAL_RUNNER_EXIT"
      exit_code=3
    fi
  fi
  if [[ "$outcome" == "PASS" ]]; then
    if [[ "$exit_code" -ne 0 ]]; then
      outcome="UNKNOWN"
      reason="ABNORMAL_RUNNER_EXIT"
      exit_code=3
    fi
  elif [[ "$exit_code" -lt 1 || "$exit_code" -gt 123 ]]; then
    outcome="UNKNOWN"
    reason="ABNORMAL_RUNNER_EXIT"
    exit_code=3
  fi
  local cleanup_row_recorded=0
  if [[ "$cleanup_status" -ne 0 ]]; then
    if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
      record_case "fixture_cleanup" FAIL "CLEANUP_FAILED" "tests/rustfs/run-d04.sh" "owned fixture cleanup or removal verification failed"
      cleanup_row_recorded=1
    fi
    printf '[rustfs-d04] ERROR: owned fixture cleanup or removal verification failed\n' >&2
    if [[ "$outcome" == "PASS" ]]; then
      outcome="ENVIRONMENT_FAILURE"
      reason="CLEANUP_FAILED"
      exit_code=2
    fi
  fi
  if [[ -z "$artifact_dir" ]]; then
    if [[ "$cleanup_status" -ne 0 ]]; then
      printf '[rustfs-d04] ERROR: owned setup cleanup uncertain; residual may remain\n' >&2
    fi
    if [[ "$outcome" == "PASS" ]]; then
      exit 1
    fi
    if [[ "$exit_code" -ge 1 && "$exit_code" -le 123 ]]; then
      exit "$exit_code"
    fi
    exit 2
  fi
  if [[ "$case_log_overflow" -ne 0 && "$outcome" == "PASS" ]]; then
    outcome="TEST_FAILURE"
    reason="CASE_EVIDENCE_BOUND"
    exit_code=1
  fi
  local cases_file=""
  local case_log_valid=0
  if [[ -n "$case_log" && -n "$case_log_identity" && -s "$case_log" ]]; then
    if [[ "$case_log_overflow" -eq 0 ]]; then
      if [[ "$outcome" == "PASS" ]]; then
        if python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-cases --file "$case_log" --require-pass >/dev/null 2>&1; then
          case_log_valid=1
        fi
      elif python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-cases --file "$case_log" >/dev/null 2>&1; then
        case_log_valid=1
      fi
    fi
  elif [[ -n "$case_log" && -n "$case_log_identity" && "$outcome" != "PASS" && "$case_log_overflow" -eq 0 && -e "$case_log" ]]; then
    case_log_valid=1
  fi
  if [[ "$case_log_valid" -eq 1 ]]; then
    cases_file="$case_log"
  elif [[ -n "$setup_failure_code" || "${setup_cleanup_failed:-0}" -ne 0 ]]; then
    cases_file=""
  else
    printf '%s\n' "[rustfs-d04] ERROR:: owned case evidence is missing or invalid" >&2
    local recovery_code=""
    local recovery_status=0
    if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
      if recovered_case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-d04-recovered.XXXXXX")"; then
        if ! chmod 600 "$recovered_case_log" \
          || ! recovered_case_log_identity="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" record-identity --path "$recovered_case_log")"; then
          recovered_case_log_identity=""
          cleanup_status=1
          setup_cleanup_failed=1
          printf '[rustfs-d04] ERROR: could not record recovered case evidence identity\n' >&2
        fi
      else
        recovered_case_log=""
      fi
    fi
    if [[ -n "$case_log" && -n "$case_log_identity" && -n "$recovered_case_log" && -n "$recovered_case_log_identity" ]]; then
      local -a recovery_args=(recover-cases --file "$case_log" --output "$recovered_case_log" --source tests/rustfs/run-d04.sh)
      if [[ "$case_log_overflow" -ne 0 ]]; then
        recovery_args+=(--overflow)
      fi
      recovery_code="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" "${recovery_args[@]}")" || recovery_status=$?
    else
      recovery_status=2
    fi
    if [[ "$recovery_status" -eq 0 && ( "$recovery_code" == "CASE_EVIDENCE_BOUND" || "$recovery_code" == "CASE_EVIDENCE_INVALID" ) ]]; then
      cases_file="$recovered_case_log"
      if [[ "$outcome" == "PASS" ]]; then
        outcome="TEST_FAILURE"
        reason="$recovery_code"
        exit_code=1
      fi
    else
      printf '[rustfs-d04] ERROR:: owned case evidence recovery failed; retaining established result\n' >&2
      cases_file=""
      if [[ "$outcome" == "PASS" ]]; then
        outcome="TEST_FAILURE"
        reason="CASE_EVIDENCE_INVALID"
        exit_code=1
      fi
    fi
  fi
  local -a finalize_args=(
    finalize-result
    --dir "$artifact_dir"
    --outcome "$outcome"
    --exit-code "$exit_code"
    --reason-code "$reason"
    --source tests/rustfs/run-d04.sh
  )
  if [[ -n "$standalone_artifact_dir" ]]; then
    finalize_args+=(--standalone-dir "$standalone_artifact_dir" --standalone-identity "$standalone_artifact_identity")
  fi
  if [[ -n "$cases_file" && -s "$cases_file" ]]; then
    finalize_args+=(--cases-file "$cases_file")
  fi
  if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
    finalize_args+=(--owned-file "$case_log" "$case_log_identity")
  fi
  if [[ -n "$recovered_case_log" && -n "$recovered_case_log_identity" ]]; then
    finalize_args+=(--owned-file "$recovered_case_log" "$recovered_case_log_identity")
  fi
  if [[ -n "$setup_failure_code" ]]; then
    finalize_args+=(--setup-failure "$setup_failure_code")
  fi
  if [[ "$cleanup_status" -ne 0 && "$cleanup_row_recorded" -eq 0 ]]; then
    finalize_args+=(--cleanup-failure)
  fi
  local finalize_status=0
  python3 "${REPO_ROOT}/tests/qa/run_artifact.py" "${finalize_args[@]}" || finalize_status=$?
  exit "$finalize_status"
}
run_sanitized() {
  local -a pipeline_status
  local child_status filter_status
  set +e
  fixture_guarded_command "$@" 2>&1 | python3 "${REPO_ROOT}/tests/qa/run_artifact.py" filter-output
  pipeline_status=("${PIPESTATUS[@]}")
  set -e
  child_status="${pipeline_status[0]:-1}"
  filter_status="${pipeline_status[1]:-1}"
  if [[ "$filter_status" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 \
      "sanitized output filter failed (status ${filter_status})"
  fi
  if [[ "$child_status" -eq 122 ]]; then
    RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before command launch"
  fi
  return "$child_status"
}
run_sanitized_capture() {
  local -a pipeline_status
  local filter_status
  set +e
  fixture_guarded_command "$@" 2>&1 | python3 "${REPO_ROOT}/tests/qa/run_artifact.py" filter-output \
    --capture "$capture_file" --max-bytes "$CAPTURE_MAX_BYTES"
  pipeline_status=("${PIPESTATUS[@]}")
  set -e
  capture_child_status="${pipeline_status[0]:-1}"
  filter_status="${pipeline_status[1]:-1}"
  if [[ -f "$capture_file" ]]; then
    capture_output="$(<"$capture_file")"
  else
    capture_output=""
  fi
  if [[ "$filter_status" -ne 0 ]]; then
    capture_filter_failed=1
    printf '[rustfs-d04] ERROR: sanitized output filter failed (status %s)\n' "$filter_status" >&2
    return 1
  fi
  capture_filter_failed=0
  if [[ "$capture_child_status" -eq 122 ]]; then
    RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before command launch"
  fi
  return "$capture_child_status"
}
# Validate a successful sanitized Cargo test capture against the exact selected
# case roster in one bounded pass. The AWK program reads the captured output
# once, requires exactly one complete libtest summary, verifies the summary
# passed count equals the unique executed case identities with zero failed,
# ignored or measured cases, rejects duplicate/wrong/additional/missing
# identities and any sanitizer suppression marker, and emits safe directives.
validate_successful_test_proof() {
  local label="$1"
  local expected_text="$2"
  local source="tests/rustfs/run-d04.sh"
  local -a expected_ids=()
  local expected_line
  while IFS= read -r expected_line; do
    [[ -n "$expected_line" ]] || continue
    expected_ids+=("$expected_line")
  done <<< "$expected_text"
  if [[ "${#expected_ids[@]}" -eq 0 ]]; then
    printf '[rustfs-d04] ERROR: %s has an empty expected case roster\n' "$label" >&2
    record_case "execution_proof" FAIL "UNEXPECTED_CASE_COUNT" "$source" "$label empty expected roster"
    test_fail UNEXPECTED_CASE_COUNT "${label} has an empty expected case roster"
  fi
  local directives
  directives="$(
    awk -v capture="$capture_file" '
      BEGIN {
        exp_n=0; exp_dup=0
        for (i=1; i<ARGC; i++) {
          id=ARGV[i]; ARGV[i]=""
          if (id=="") continue
          if (id in expected) { exp_dup=1 }
          else { expected[id]=1; order[++exp_n]=id }
        }
        summary_seen=0; summary_complete=0; malformed_summary=0
        summary_status=""; summary_passed=-1; summary_failed=-1
        summary_ignored=-1; summary_measured=-1
        suppressed=0; malformed_case=0; failed_lines=0; ignored_lines=0
        ok_total=0; ok_unique=0; rows=0
        while ((getline line < capture) > 0) {
          rows++
          if (line == "output sanitized: additional lines suppressed") {
            suppressed=1
            continue
          }
          if (line ~ /^test result:/) {
            summary_seen++
            if (line ~ /^test result: (ok|FAILED)\. [0-9]+ passed; [0-9]+ failed; [0-9]+ ignored; [0-9]+ measured; [0-9]+ filtered out$/) {
              summary_complete++
              split(line, f, /[ .;]+/)
              summary_status=f[3]
              summary_passed=f[4]+0
              summary_failed=f[6]+0
              summary_ignored=f[8]+0
              summary_measured=f[10]+0
            } else {
              malformed_summary=1
            }
            continue
          }
          if (line ~ /^test [A-Za-z0-9_.:-]+ \.\.\. (ok|FAILED|ignored)$/) {
            rest=line
            sub(/^test /, "", rest)
            pos=index(rest, " ... ")
            id=substr(rest, 1, pos-1)
            status=substr(rest, pos+5)
            if (status=="ok") {
              ok_line[id]++
              ok_total++
              if (!(id in seen_ok)) {
                seen_ok[id]=1
                ok_names[++ok_unique]=id
              }
            } else if (status=="FAILED") {
              failed_line[id]++
              failed_lines++
            } else {
              ignored_line[id]++
              ignored_lines++
            }
            continue
          }
          if (line ~ /^panic-location /) continue
          if (line ~ /^test /) malformed_case=1
        }
        overall=1
        if (exp_dup) overall=0
        if (suppressed || malformed_case || malformed_summary) overall=0
        if (summary_seen != 1 || summary_complete != 1) overall=0
        if (summary_status != "ok") overall=0
        if (summary_failed != 0 || summary_ignored != 0 || summary_measured != 0) overall=0
        if (summary_passed != ok_unique) overall=0
        if (ok_total != ok_unique) overall=0
        if (failed_lines != 0 || ignored_lines != 0) overall=0
        missing=0; duplicate=0; unexpected=0
        for (i=1; i<=exp_n; i++) {
          id=order[i]
          if (ok_line[id] == 0) missing++
          if (ok_line[id] > 1) duplicate++
          if ((id in failed_line) || (id in ignored_line)) duplicate++
        }
        for (i=1; i<=ok_unique; i++) {
          id=ok_names[i]
          if (!(id in expected)) unexpected++
        }
        if (missing || duplicate || unexpected) overall=0
        if (ok_unique != exp_n) overall=0
        for (i=1; i<=exp_n; i++) {
          id=order[i]
          status="PASS"; code=""; reason="executed"
          if (ok_line[id] > 1) {
            status="FAIL"; code="UNEXPECTED_CASE_COUNT"; reason="duplicated execution"
          } else if ((id in failed_line) || (id in ignored_line)) {
            status="FAIL"; code="UNEXPECTED_CASE_COUNT"; reason="failed or ignored case line"
          } else if (ok_line[id] == 0) {
            status="NOT_RUN"; code="UNEXPECTED_CASE_COUNT"; reason="selected case not executed"
          } else if (!overall) {
            status="FAIL"; code="UNEXPECTED_CASE_COUNT"; reason="execution proof mismatch"
          }
          if (code == "") code="-"
          printf "case\t%s\t%s\t%s\t%s\n", status, code, id, reason
        }
        extra_printed=0
        for (i=1; i<=ok_unique; i++) {
          id=ok_names[i]
          if (!(id in expected) && extra_printed < 64) {
            printf "case\tFAIL\tUNEXPECTED_CASE_COUNT\t%s\t%s\n", id, "unexpected executed case"
            extra_printed++
          }
        }
        for (id in failed_line) {
          if (!(id in expected) && extra_printed < 64) {
            printf "case\tFAIL\tUNEXPECTED_CASE_COUNT\t%s\t%s\n", id, "unexpected failed case line"
            extra_printed++
          }
        }
        for (id in ignored_line) {
          if (!(id in expected) && extra_printed < 64) {
            printf "case\tFAIL\tUNEXPECTED_CASE_COUNT\t%s\t%s\n", id, "unexpected ignored case line"
            extra_printed++
          }
        }
        printf "summary\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n", overall, exp_n, rows, ok_unique, ok_total, summary_seen, summary_complete, summary_passed, summary_failed, summary_ignored, summary_measured, suppressed, malformed_case, malformed_summary, failed_lines, ignored_lines, missing, duplicate, unexpected
      }
    ' "${expected_ids[@]}"
  )"
  local directive
  local -a fields
  local overall="0"
  local exp_n=0 rows=0 ok_unique=0 ok_total=0 summary_seen=0 summary_complete=0
  local summary_passed=-1 summary_failed=-1 summary_ignored=-1 summary_measured=-1
  local suppressed=0 malformed_case=0 malformed_summary=0 failed_lines=0 ignored_lines=0
  local missing=0 duplicate=0 unexpected=0
  while IFS= read -r directive; do
    [[ -n "$directive" ]] || continue
    IFS=$'\t' read -r -a fields <<< "$directive"
    if [[ "${fields[0]:-}" == "case" ]]; then
      if [[ "${fields[1]:-}" == "PASS" ]]; then
        record_case "${fields[3]:-}" PASS "" "$source" "$label"
      else
        record_case "${fields[3]:-}" "${fields[1]:-FAIL}" "${fields[2]:-UNEXPECTED_CASE_COUNT}" \
          "$source" "$label ${fields[4]:-execution proof mismatch}"
      fi
    elif [[ "${fields[0]:-}" == "summary" ]]; then
      overall="${fields[1]:-0}"
      exp_n="${fields[2]:-0}"
      rows="${fields[3]:-0}"
      ok_unique="${fields[4]:-0}"
      ok_total="${fields[5]:-0}"
      summary_seen="${fields[6]:-0}"
      summary_complete="${fields[7]:-0}"
      summary_passed="${fields[8]:--1}"
      summary_failed="${fields[9]:--1}"
      summary_ignored="${fields[10]:--1}"
      summary_measured="${fields[11]:--1}"
      suppressed="${fields[12]:-0}"
      malformed_case="${fields[13]:-0}"
      malformed_summary="${fields[14]:-0}"
      failed_lines="${fields[15]:-0}"
      ignored_lines="${fields[16]:-0}"
      missing="${fields[17]:-0}"
      duplicate="${fields[18]:-0}"
      unexpected="${fields[19]:-0}"
    fi
  done <<< "$directives"
  if [[ "$overall" != "1" ]]; then
    local reported_failed="$summary_failed"
    if [[ "$reported_failed" -lt 0 ]]; then
      reported_failed="$failed_lines"
    fi
    printf '[rustfs-d04] ERROR: %s executed %s passed / %s failed; expected %s passed and 0 failed (proof summary=%s/%s unique_ok=%s failed_lines=%s ignored_lines=%s suppressed=%s malformed_case=%s malformed_summary=%s missing=%s duplicate=%s unexpected=%s)\n' \
      "$label" "$ok_unique" "$reported_failed" "$exp_n" \
      "$summary_complete" "$summary_seen" "$ok_unique" "$failed_lines" "$ignored_lines" \
      "$suppressed" "$malformed_case" "$malformed_summary" "$missing" "$duplicate" "$unexpected" >&2
    test_fail UNEXPECTED_CASE_COUNT "${label} execution proof mismatch"
  fi
}

mode="full"
mode_selected=0
child_artifact_arg=""
usage_error=0
usage_text="usage: $0 [--artifact-dir DIR] [--credential-smoke|--credential-boundary-smoke|--core-preparation-smoke|--metadata-smoke|--standalone-counter-regression|--publication|--publication-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke|--lifecycle-smoke|--lifecycle-integration-smoke|--host-smoke|--active-smoke|--activation-evidence-smoke]"
while [[ "$#" -gt 0 ]]; do
  case "$1" in
    --artifact-dir)
      if [[ "$#" -ge 2 ]]; then
        child_artifact_arg="$2"
        shift 2
      else
        usage_error=1
        shift
      fi
      ;;
    --artifact-dir=*)
      child_artifact_arg="${1#*=}"
      shift
      ;;
    --credential-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="credential-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --credential-boundary-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="credential-boundary-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --core-preparation-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="core-preparation-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --metadata-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="metadata-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --standalone-counter-regression)
      if [[ "$mode_selected" -eq 0 ]]; then mode="standalone-counter-regression"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --publication)
      if [[ "$mode_selected" -eq 0 ]]; then mode="publication"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --publication-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="publication-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --authority-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="authority-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --authority-rpc-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="authority-rpc-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --reader-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="reader-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --writer-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="writer-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --writer-f2-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="writer-f2-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --lifecycle-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="lifecycle-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --lifecycle-integration-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="lifecycle-integration-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --host-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="host-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --active-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="active-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    --activation-evidence-smoke)
      if [[ "$mode_selected" -eq 0 ]]; then mode="activation-evidence-smoke"; mode_selected=1; else usage_error=1; fi
      shift ;;
    *)
      usage_error=1
      shift
      ;;
  esac
done
if [[ -n "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
  fixture_supervised=1
fi
stage_dir="${QUERVANT_FIXTURE_STAGE_DIR:-}"
if [[ -n "${CODEGRINDER_CHECK_ARTIFACT_DIR+x}" ]]; then
  artifact_dir="${CODEGRINDER_CHECK_ARTIFACT_DIR}"
  if [[ -z "$artifact_dir" ]]; then
    printf '[rustfs-d04] ERROR: CODEGRINDER_CHECK_ARTIFACT_DIR is set but empty\n' >&2
    exit 2
  fi
  if ! python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-dir "$artifact_dir"; then
    printf '[rustfs-d04] ERROR: CODEGRINDER_CHECK_ARTIFACT_DIR is not an owned private directory\n' >&2
    exit 2
  fi
elif [[ "$fixture_supervised" == "1" && -n "$child_artifact_arg" ]]; then
  artifact_dir="$child_artifact_arg"
  if ! python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-dir "$artifact_dir"; then
    printf '[rustfs-d04] ERROR: --artifact-dir is not an owned private directory\n' >&2
    exit 2
  fi
elif [[ "$fixture_supervised" == "1" && -n "$stage_dir" ]]; then
  artifact_dir="$stage_dir"
  if ! python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-dir "$artifact_dir"; then
    printf '[rustfs-d04] ERROR: staged artifact directory is not private\n' >&2
    exit 2
  fi
elif [[ -n "$child_artifact_arg" ]]; then
  artifact_dir="$child_artifact_arg"
  if ! python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-dir "$artifact_dir"; then
    printf '[rustfs-d04] ERROR: --artifact-dir is not an owned private directory\n' >&2
    exit 2
  fi
fi
trap finish_exit EXIT
trap 'result_outcome="UNKNOWN"; result_reason="INTERRUPTED"; result_exit=3; exit 3' TERM INT
if [[ -z "$artifact_dir" ]]; then
  standalone_status=0
  standalone_artifact_dir="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-d04-artifact.XXXXXX" 2>/dev/null)" || standalone_status=$?
  if [[ "$standalone_status" -ne 0 || -z "$standalone_artifact_dir" ]]; then
    standalone_artifact_dir=""
    setup_allocation_failed "STANDALONE_SETUP_FAILED" "could not create private standalone artifact directory" "$standalone_status"
  fi
  if ! chmod 700 "$standalone_artifact_dir"; then
    setup_identity_failed "STANDALONE_SETUP_FAILED" "ENVIRONMENT_FAILURE" "SETUP_PERMISSIONS_FAILED" 2 "could not secure private standalone artifact directory"
  fi
  if ! standalone_artifact_identity="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" record-identity --directory --path "$standalone_artifact_dir" 2>/dev/null)"; then
    standalone_artifact_identity=""
    setup_identity_failed "STANDALONE_SETUP_FAILED" "UNKNOWN" "SETUP_IDENTITY_FAILED" 3 "could not record private standalone artifact directory identity"
  fi
  artifact_dir="$standalone_artifact_dir"
fi
if [[ "$usage_error" -eq 1 ]]; then
  usage_fail "$usage_text"
fi
setup_status=0
case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-d04-cases.XXXXXX" 2>/dev/null)" || setup_status=$?
if [[ "$setup_status" -ne 0 || -z "$case_log" ]]; then
  case_log=""
  setup_allocation_failed "CASE_LOG_SETUP_FAILED" "could not create private case evidence file" "$setup_status"
fi
if ! chmod 600 "$case_log"; then
  setup_identity_failed "CASE_LOG_SETUP_FAILED" "ENVIRONMENT_FAILURE" "SETUP_PERMISSIONS_FAILED" 2 "could not secure private case evidence file"
fi
if ! case_log_identity="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" record-identity --path "$case_log" 2>/dev/null)"; then
  case_log_identity=""
  setup_identity_failed "CASE_LOG_IDENTITY_FAILED" "UNKNOWN" "SETUP_IDENTITY_FAILED" 3 "could not record private case evidence identity"
fi
setup_status=0
capture_file="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-d04-capture.XXXXXX" 2>/dev/null)" || setup_status=$?
if [[ "$setup_status" -ne 0 || -z "$capture_file" ]]; then
  capture_file=""
  setup_allocation_failed "CAPTURE_SETUP_FAILED" "could not create private sanitized capture file" "$setup_status"
fi
if ! chmod 600 "$capture_file"; then
  setup_identity_failed "CAPTURE_SETUP_FAILED" "ENVIRONMENT_FAILURE" "SETUP_PERMISSIONS_FAILED" 2 "could not secure private sanitized capture file"
fi
if ! capture_file_identity="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" record-identity --path "$capture_file" 2>/dev/null)"; then
  capture_file_identity=""
  setup_identity_failed "CAPTURE_IDENTITY_FAILED" "UNKNOWN" "SETUP_IDENTITY_FAILED" 3 "could not record private sanitized capture identity"
fi

required_env=(
  QUERVANT_RUSTFS_ENDPOINT
  QUERVANT_RUSTFS_REGION
  QUERVANT_RUSTFS_BUCKET
  QUERVANT_RUSTFS_ACCESS_KEY
  QUERVANT_RUSTFS_SECRET_KEY
)

missing=0
present=0
for name in "${required_env[@]}"; do
  if [[ -n "${!name:-}" ]]; then
    present=$((present + 1))
  else
    missing=$((missing + 1))
  fi
done

owned_project=0
runtime=""
project=""
readiness_config=""


if [[ "$fixture_supervised" == "1" ]]; then
  if [[ "${QUERVANT_FIXTURE_EXTERNAL_SUPPLIED:-0}" == "1" && "$present" -eq 0 ]]; then
    RESULT_REASON=UNBOUNDED_EXTERNAL_PROVIDER env_fail "bounded run refuses a supplied provider without a verified dedicated enforced boundary"
  fi
  if [[ "$present" -gt 0 ]]; then
    if [[ "$present" -lt 5 ]] || ! python3 "${REPO_ROOT}/tests/fixture/supervisor.py" attach-provider \
      --capability "${QUERVANT_FIXTURE_CAPABILITY}" --env-out "${QUERVANT_FIXTURE_SESSION_DIR}/attach.env"; then
      rm -f "${QUERVANT_FIXTURE_SESSION_DIR}/attach.env"
      RESULT_REASON=UNBOUNDED_EXTERNAL_PROVIDER env_fail "bounded run refuses a supplied provider without a verified dedicated enforced boundary"
    fi
    rm -f "${QUERVANT_FIXTURE_SESSION_DIR}/attach.env"
  fi
  fixture_phase "pre-prebuild" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before prebuild"
  }
  prebuild_status=0
  case "$mode" in
    credential-smoke|credential-boundary-smoke)
      run_sanitized cargo test --locked -p quervant-objectstore --features s3 --tests --no-run >/dev/null || prebuild_status=$?
      ;;
    core-preparation-smoke|standalone-counter-regression)
      run_sanitized cargo test --locked -p quervant-core --all-features --tests --no-run >/dev/null || prebuild_status=$?
      ;;
    full)
      run_sanitized cargo test --locked -p quervant-objectstore --features s3 --tests --no-run >/dev/null || prebuild_status=$?
      if [[ "$prebuild_status" -eq 0 ]]; then
        run_sanitized cargo test --locked -p quervant-core --all-features --tests --no-run >/dev/null || prebuild_status=$?
      fi
      if [[ "$prebuild_status" -eq 0 ]]; then
        run_sanitized cargo test --locked -p quervant-distributed --all-features --all-targets --no-run >/dev/null || prebuild_status=$?
      fi
      ;;
    *)
      run_sanitized cargo test --locked -p quervant-distributed --all-features --all-targets --no-run >/dev/null || prebuild_status=$?
      ;;
  esac
  if [[ "$prebuild_status" -ne 0 ]]; then
    unknown_fail BUILD_FAILED "$prebuild_status" "prebuild of exact fixture target configuration failed with status ${prebuild_status}"
  fi
  fixture_phase "post-prebuild" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed after prebuild"
  }
  fixture_env_file="${QUERVANT_FIXTURE_SESSION_DIR}/fixture.env"
  if ! python3 "${REPO_ROOT}/tests/fixture/supervisor.py" start \
    --capability "${QUERVANT_FIXTURE_CAPABILITY}" --env-out "$fixture_env_file" --with-provider; then
    RESULT_REASON=RUSTFS_FIXTURE_STARTUP_FAILED env_fail "owned RustFS fixture startup failed"
  fi
  # shellcheck disable=SC1090
  set -a
  . "$fixture_env_file"
  set +a
  fixture_owner_token="${QUERVANT_FIXTURE_RESOURCE_OWNER:-}"
  fixture_provider_reused="${QUERVANT_FIXTURE_PROVIDER_REUSED:-0}"
  export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="${REPO_ROOT}/tests/fixture/cargo-worker-runner.py"
  log "using supervised owned RustFS fixture on ${QUERVANT_RUSTFS_ENDPOINT}"
else
if [[ "$present" -gt 0 && "$missing" -gt 0 ]]; then
  RESULT_REASON=PARTIAL_RUSTFS_CONFIGURATION env_fail "partial QUERVANT_RUSTFS_* configuration: supply all five variables or none"
fi

if [[ "$present" -eq 0 ]]; then
  if command -v podman >/dev/null 2>&1; then
    runtime=podman
  elif command -v docker >/dev/null 2>&1; then
    runtime=docker
  else
    RESULT_REASON=NO_CONTAINER_RUNTIME env_fail "no container runtime (podman/docker) available for the owned RustFS fixture"
  fi

  project="quervant-d04-rustfs-$$-$(date +%s)"
  port="${RUSTFS_PORT:-$((20000 + RANDOM % 20000))}"
  console_port="${RUSTFS_CONSOLE_PORT:-$((port + 1))}"
  export RUSTFS_PORT="$port"
  export RUSTFS_CONSOLE_PORT="$console_port"
  export RUSTFS_ACCESS_KEY="quervant-d04-access-$$"
  # A fresh 256-bit secret from Python's standard library; never derived from
  # a timestamp/PID/counter and never placed on a command line or in a log.
  if ! fixture_secret="$(python3 -c 'import secrets; print(secrets.token_hex(32))' 2>/dev/null)"; then
    RESULT_REASON=FIXTURE_SECRET_UNAVAILABLE env_fail "could not generate a private owned-fixture secret"
  fi
  if [[ ! "$fixture_secret" =~ ^[0-9a-f]{64}$ ]]; then
    RESULT_REASON=FIXTURE_SECRET_UNAVAILABLE env_fail "could not generate a private owned-fixture secret"
  fi
  export RUSTFS_SECRET_KEY="$fixture_secret"
  export QUERVANT_RUSTFS_ENDPOINT="http://127.0.0.1:${port}"
  export QUERVANT_RUSTFS_REGION="us-east-1"
  export QUERVANT_RUSTFS_BUCKET="quervant-d04-$$"
  export QUERVANT_RUSTFS_ACCESS_KEY="$RUSTFS_ACCESS_KEY"
  export QUERVANT_RUSTFS_SECRET_KEY="$fixture_secret"
  owned_project=1

  log "starting digest-pinned RustFS fixture in project ${project} on port ${port}"
  # Compose can echo its environment (including RUSTFS_SECRET_KEY) on either
  # stream, so a failed startup is reported only as a fixed credential-free
  # error and the owned-project cleanup trap still runs.
  if ! "$runtime" compose -p "$project" -f "$COMPOSE_FILE" up -d >/dev/null 2>&1; then
    RESULT_REASON=COMPOSE_STARTUP_FAILED env_fail "owned RustFS fixture compose startup failed"
  fi
else
  log "using the supplied external RustFS service without owning or deleting it"
fi
fi

# Credentials must never appear on a command line, so the signed readiness
# probe reads them from a mode-0600 temporary curl config.
setup_failure_code="READINESS_CONFIG_SETUP_FAILED"
readiness_config="$(umask 077 && mktemp)"
setup_failure_code=""
if ! readiness_config_identity="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" record-identity --path "$readiness_config" 2>/dev/null)"; then
  readiness_config_identity=""
  setup_failure_code="READINESS_CONFIG_FAILED"
  setup_cleanup_failed=1
  printf '[rustfs-d04] ERROR: could not record private readiness configuration identity\n' >&2
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="READINESS_CONFIG_FAILED"
  result_exit=2
  exit 2
fi
curl_escape() {
  local value="$1"
  value="${value//\\/\\\\}"
  value="${value//\"/\\\"}"
  printf '%s' "$value"
}
readiness_payload="$(printf 'silent\nshow-error\nmax-time = 5\nretry = 0\nuser = "%s"\naws-sigv4 = "%s"\nurl = "%s/"\n' \
  "$(curl_escape "${QUERVANT_RUSTFS_ACCESS_KEY}:${QUERVANT_RUSTFS_SECRET_KEY}")" \
  "$(curl_escape "aws:amz:${QUERVANT_RUSTFS_REGION}:s3")" \
  "$(curl_escape "${QUERVANT_RUSTFS_ENDPOINT}")")"
if [[ "${#readiness_payload}" -gt 4096 ]]; then
  RESULT_REASON=READINESS_CONFIG_BOUND env_fail "fixture readiness configuration exceeds its bound"
fi
printf '%s' "$readiness_payload" > "$readiness_config"

log "waiting for the S3 API health and authenticated readiness"
ready=0
for _ in $(seq 1 90); do
  # `/health` can report liveness before storage/IAM quorum is available, so an
  # authenticated request must also succeed before tests may interpret denials.
  health_status=0
  fixture_guarded_command curl -fsS "${QUERVANT_RUSTFS_ENDPOINT}/health" >/dev/null 2>&1 || health_status=$?
  if [[ "$health_status" -eq 122 ]]; then
    RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before readiness probe"
  fi
  if [[ "$health_status" -eq 0 ]]; then
    auth_status=0
    fixture_guarded_command curl --config "$readiness_config" >/dev/null 2>&1 || auth_status=$?
    if [[ "$auth_status" -eq 122 ]]; then
      RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before readiness probe"
    fi
    if [[ "$auth_status" -eq 0 ]]; then
      ready=1
      break
    fi
  fi
  sleep 1
done
if [[ "$ready" != "1" ]]; then
  RESULT_REASON=RUSTFS_NOT_READY env_fail "RustFS did not reach authenticated readiness at ${QUERVANT_RUSTFS_ENDPOINT}"
fi

if [[ ! -d "${SCRIPT_DIR}/../../crates/quervant-objectstore" ]]; then
  test_fail SOURCE_UNAVAILABLE "objectstore test sources are unavailable"
fi

extract_listed_cases() {
  printf '%s\n' "$1" \
    | sed -n 's/^\([A-Za-z0-9_.:-][A-Za-z0-9_.:-]*\): test$/\1/p'
}

select_listed_substring() {
  local listing="$1" filter="$2"
  extract_listed_cases "$listing" | grep -F -- "$filter" || true
}

discover_target_listing() {
  local kind="$1" target="$2"
  fixture_phase "discover:${kind}:${target}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before discovery"
  }
  local key="${kind}:${target}"
  if [[ "$discovered_target_key" == "$key" && -n "$discovered_target_listing" ]]; then
    captured_listing="$discovered_target_listing"
    return 0
  fi
  local -a cmd
  case "$kind" in
    objectstore)
      cmd=(cargo test --locked -p quervant-objectstore --features s3 --test "$target" -- --list --ignored)
      ;;
    core)
      cmd=(cargo test --locked -p quervant-core --all-features --test "$target" -- --list --ignored)
      ;;
    distributed)
      cmd=(cargo test --locked -p quervant-distributed --all-features --test "$target" -- --list --ignored)
      ;;
    *)
      test_fail INVALID_CASE_SELECTION "unknown discovery kind ${kind}"
      ;;
  esac
  log "verifying ${target} has executable tests"
  discover_listing_or_fail "${target} discovery failed" "${cmd[@]}"
  discovered_target_key="$key"
  discovered_target_listing="$captured_listing"
  captured_listing="$discovered_target_listing"
}

require_pinned_listing_names() {
  local subject="$1" listing="$2"
  shift 2
  local name
  for name in "$@"; do
    if [[ "$(grep -Fxc "${name}: test" <<< "$listing")" != "1" ]]; then
      test_fail MISSING_MANDATORY_CASE "${subject} is missing executable test ${name}"
    fi
  done
}

require_unique_selection() {
  local label="$1" names="$2"
  local duplicates
  if [[ -z "$names" ]]; then
    test_fail MISSING_MANDATORY_CASE "${label} has no discovered executable tests"
  fi
  duplicates="$(printf '%s\n' "$names" | sort | uniq -d)"
  if [[ -n "$duplicates" ]]; then
    test_fail MISSING_MANDATORY_CASE "${label} has duplicate discovered executable tests: ${duplicates}"
  fi
}

discover_listing_or_fail() {
  local message="$1"
  shift
  local status=0
  run_sanitized_capture "$@" || status=$?
  captured_listing="$capture_output"
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${message} (output filter failed)"
  fi
  if [[ "$status" -ne 0 ]]; then
    unknown_fail DISCOVERY_FAILED "$status" "${message} with status ${status}"
  fi
}

run_target() {
  local target="$1"
  shift
  fixture_phase "target:${target}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${target}"
  }
  log "running ${target} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  local status=0
  run_sanitized_capture cargo test --locked -p quervant-objectstore --features s3 --test "$target" -- \
    --ignored --test-threads=1 "$@" || status=$?
  if [[ -n "$capture_output" ]]; then
    printf '%s\n' "$capture_output"
  fi
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${target} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    return "$status"
  fi
  validate_successful_test_proof "$target" "$expected_execution_cases"
}

run_core_target() {
  local target="$1"
  shift
  fixture_phase "core:${target}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${target}"
  }
  log "running core ${target} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  local status=0
  run_sanitized_capture cargo test --locked -p quervant-core --all-features --test "$target" -- \
    --ignored --test-threads=1 "$@" || status=$?
  if [[ -n "$capture_output" ]]; then
    printf '%s\n' "$capture_output"
  fi
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${target} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    return "$status"
  fi
  validate_successful_test_proof "$target" "$expected_execution_cases"
}

# Discover one exact core case; a missing runtime, build or test is a failure,
# never a passing skip.
require_core_case() {
  local target="$1"
  local name="$2"
  discover_target_listing core "$target"
  if [[ "$(grep -Fxc "${name}: test" <<< "$discovered_target_listing")" != "1" ]]; then
    test_fail MISSING_MANDATORY_CASE "${target} is missing executable test ${name}"
  fi
}

run_distributed_target() {
  local target="$1"
  shift
  fixture_phase "distributed:${target}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${target}"
  }
  # The real-provider metadata future is large; keep an explicit bounded stack
  # instead of relying on the harness default. This is a harness resource bound.
  export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"
  log "running distributed ${target} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  local status=0
  run_sanitized_capture cargo test --locked -p quervant-distributed --all-features --test "$target" -- \
    --ignored --test-threads=1 "$@" || status=$?
  if [[ -n "$capture_output" ]]; then
    printf '%s\n' "$capture_output"
  fi
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${target} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    return "$status"
  fi
  validate_successful_test_proof "$target" "$expected_execution_cases"
}

# Discover one exact Distributed case; a missing runtime, build or test is a
# failure, never a passing skip.
require_distributed_case() {
  local target="$1"
  local name="$2"
  discover_target_listing distributed "$target"
  if [[ "$(grep -Fxc "${name}: test" <<< "$discovered_target_listing")" != "1" ]]; then
    test_fail MISSING_MANDATORY_CASE "${target} is missing executable test ${name}"
  fi
}

# Resolve and check the pinned vendored protoc before a Distributed target.
require_pinned_protoc() {
  local resolved
  log "resolving and checking the pinned vendored protoc"
  local fetch_status=0
  fixture_phase "pre-protoc-fetch" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before protoc resolution"
  }
  if [[ -n "${PROTOC:-}" ]]; then
    if ! resolved="$(python3 tests/etcd/protoc-path.py 2>/dev/null)"; then
      RESULT_REASON=PROTOC_UNAVAILABLE env_fail "could not resolve the pinned vendored protoc"
    fi
    if [[ "$(realpath "$PROTOC")" != "$(realpath "$resolved")" ]]; then
      RESULT_REASON=PROTOC_MISMATCH env_fail "ambient PROTOC is not the pinned vendored binary"
    fi
  else
    run_sanitized cargo fetch --locked >/dev/null || fetch_status=$?
    if [[ "$fetch_status" -ne 0 ]]; then
      if [[ "$fetch_status" -lt 1 || "$fetch_status" -gt 123 ]]; then
        unknown_fail ABNORMAL_CHILD_EXIT 3 "cargo fetch --locked failed with abnormal status ${fetch_status}"
      fi
      RESULT_REASON=CARGO_FETCH_FAILED env_fail "cargo fetch --locked failed while resolving the pinned vendored protoc"
    fi
    if ! resolved="$(python3 tests/etcd/protoc-path.py 2>/dev/null)"; then
      RESULT_REASON=PROTOC_UNAVAILABLE env_fail "could not resolve the pinned vendored protoc"
    fi
    export PROTOC="$resolved"
  fi
  protoc_version_status=0
  protoc_version="$(fixture_guarded_command "$PROTOC" --version 2>/dev/null)" || protoc_version_status=$?
  if [[ "$protoc_version_status" -eq 122 ]]; then
    RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before protoc version"
  fi
  if [[ "$protoc_version" != "libprotoc 31.1" ]]; then
    RESULT_REASON=PROTOC_VERSION env_fail "unexpected pinned protoc version"
  fi
}

# Extract the exact allowlisted `test <name> ... FAILED` identities from a
# sanitized Cargo output capture. Returns one per line, sorted and unique.
extract_failed_cases() {
  local output="$1"
  printf '%s\n' "$output" \
    | sed -n 's/^test \([A-Za-z0-9_.:-]*\) \.\.\. FAILED$/\1/p' \
    | sort -u
}

# Extract bounded repository-relative Rust panic locations emitted by the shared
# output filter. Returns one per line, sorted and unique.
extract_panic_locations() {
  local output="$1"
  printf '%s\n' "$output" \
    | sed -n 's/^panic-location \(\(crates\|tests\|benchmarks\)\/[A-Za-z0-9_./-]*\.rs\):\([0-9][0-9]*\):\([0-9][0-9]*\)$/\1:\3:\4/p' \
    | grep -v -E '/(\.|\.\.)(/|$)' \
    | sort -u || true
}

# Classify a failed exact Cargo invocation only when sanitized output names
# exactly the selected failed test and one allowlisted repository panic source
# location. A bare libtest FAILED line or an ambiguous Cargo exit remains UNKNOWN.
classify_exact_failed_case() {
  local label="$1"
  local selected="$2"
  local status="$3"
  local output="$4"
  local failed_names count failed_name locations location_count location path line column
  failed_names="$(extract_failed_cases "$output")"
  count="$(printf '%s\n' "$failed_names" | grep -c . || true)"
  if [[ "$count" != "1" ]]; then
    return 0
  fi
  failed_name="$(printf '%s\n' "$failed_names" | head -n 1)"
  if [[ "$failed_name" != "$selected" ]]; then
    record_case "$failed_name" FAIL "EXIT_${status}" "tests/rustfs/run-d04.sh" "$label"
    unknown_fail CASE_UNEXPECTED_FAILURE "$status" "${label} reported unexpected failed case ${failed_name} with status ${status}"
  fi
  locations="$(extract_panic_locations "$output")"
  location_count="$(printf '%s\n' "$locations" | grep -c . || true)"
  if [[ "$location_count" != "1" ]]; then
    return 0
  fi
  location="$(printf '%s\n' "$locations" | head -n 1)"
  path="${location%%:*}"
  local remainder="${location#*:}"
  line="${remainder%%:*}"
  column="${remainder#*:}"
  if [[ ! "$path" =~ ^(crates|tests|benchmarks)/[A-Za-z0-9_./-]+\.rs$ ]] \
    || [[ "$path" == *"/../"* || "$path" == *"/./"* || "$path" == "../"* || "$path" == "./"* ]] \
    || [[ ! "$line" =~ ^[0-9]{1,7}$ || ! "$column" =~ ^[0-9]{1,7}$ ]]; then
    return 0
  fi
  if [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
    return 0
  fi
  record_case "$failed_name" FAIL "ASSERTION_FAILED" "$path" "$label line ${line} column ${column}"
  printf '[rustfs-d04] ERROR: %s %s failed at %s:%s:%s (status %s)\n' \
    "$label" "$failed_name" "$path" "$line" "$column" "$status" >&2
  test_fail TEST_CASE_FAILED "${label} ${failed_name} failed with status ${status}"
}

# Execute one discovered ignored crate-internal case exactly once and require
# the sanitized Cargo output to prove that exact identity executed once with one
# passed, zero failed, zero ignored and zero measured cases.
run_distributed_lib_exact() {
  local label="$1"
  local name="$2"
  fixture_phase "case:${name}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${name}"
  }
  local output status=0
  log "running ${label} ${name} serially"
  run_sanitized_capture cargo test --locked -p quervant-distributed --all-features --lib -- \
    --ignored --test-threads=1 --exact "$name" || status=$?
  output="$capture_output"
  printf '%s\n' "$output"
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    record_case "$name" ERROR "OUTPUT_FILTER_FAILED" "tests/rustfs/run-d04.sh" "$label output filter failed"
    unknown_fail OUTPUT_FILTER_FAILED 3 "${label} ${name} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    if [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
      record_case "$name" FAIL "EXIT_${status}" "tests/rustfs/run-d04.sh" "$label"
      unknown_fail ABNORMAL_CHILD_EXIT 3 "${label} ${name} failed with abnormal status ${status}"
    fi
    classify_exact_failed_case "$label" "$name" "$status" "$output"
    record_case "$name" FAIL "EXIT_${status}" "tests/rustfs/run-d04.sh" "$label"
    unknown_fail CASE_COMMAND_UNKNOWN "$status" "${label} ${name} failed with status ${status}"
  fi
  validate_successful_test_proof "${label} ${name}" "$name"
}

run_distributed_test_exact() {
  local label="$1"
  local target="$2"
  local name="$3"
  fixture_phase "case:${name}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${name}"
  }
  local output status=0
  log "running ${label} ${name} serially"
  run_sanitized_capture cargo test --locked -p quervant-distributed --all-features --test "$target" -- \
    --ignored --test-threads=1 --exact "$name" || status=$?
  output="$capture_output"
  printf '%s\n' "$output"
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    record_case "$name" ERROR "OUTPUT_FILTER_FAILED" "tests/rustfs/run-d04.sh" "$label output filter failed"
    unknown_fail OUTPUT_FILTER_FAILED 3 "${label} ${name} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    if [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
      record_case "$name" FAIL "EXIT_${status}" "tests/rustfs/run-d04.sh" "$label"
      unknown_fail ABNORMAL_CHILD_EXIT 3 "${label} ${name} failed with abnormal status ${status}"
    fi
    classify_exact_failed_case "$label" "$name" "$status" "$output"
    record_case "$name" FAIL "EXIT_${status}" "tests/rustfs/run-d04.sh" "$label"
    unknown_fail CASE_COMMAND_UNKNOWN "$status" "${label} ${name} failed with status ${status}"
  fi
  validate_successful_test_proof "${label} ${name}" "$name"
}

# Execute a broad ignored Distributed target/lib selection and require the
# sanitized output to prove exactly the expected selected cases executed once.
run_distributed_lib_proof() {
  local label="$1"
  local expected="$2"
  shift 2
  fixture_phase "proof:${label}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${label}"
  }
  export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"
  log "running ${label} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  local status=0
  run_sanitized_capture cargo test --locked -p quervant-distributed --all-features --lib -- \
    --ignored --test-threads=1 "$@" || status=$?
  if [[ -n "$capture_output" ]]; then
    printf '%s\n' "$capture_output"
  fi
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${label} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${label} failed with status ${status}"
  fi
  validate_successful_test_proof "$label" "$expected"
}

run_distributed_target_proof() {
  local label="$1"
  local target="$2"
  local expected="$3"
  shift 3
  fixture_phase "proof:${label}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${label}"
  }
  export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"
  log "running ${label} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  local status=0
  run_sanitized_capture cargo test --locked -p quervant-distributed --all-features --test "$target" -- \
    --ignored --test-threads=1 "$@" || status=$?
  if [[ -n "$capture_output" ]]; then
    printf '%s\n' "$capture_output"
  fi
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${label} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${label} failed with status ${status}"
  fi
  validate_successful_test_proof "$label" "$expected"
}

if [[ "$mode" == "publication" || "$mode" == "publication-smoke" || "$mode" == "authority-smoke" || "$mode" == "authority-rpc-smoke" || "$mode" == "reader-smoke" || "$mode" == "writer-smoke" || "$mode" == "writer-f2-smoke" || "$mode" == "lifecycle-smoke" || "$mode" == "lifecycle-integration-smoke" || "$mode" == "host-smoke" || "$mode" == "active-smoke" || "$mode" == "activation-evidence-smoke" ]]; then
  # The combined owned-etcd + real-provider target polls a large orchestration
  # future; keep a bounded, explicit test-thread stack rather than relying on
  # the harness default.
  export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"
  require_pinned_protoc
  if [[ "$mode" == "publication" || "$mode" == "active-smoke" ]]; then
    log "verifying ${PUBLICATION_TARGET} has every executable case"
    discover_listing_or_fail "${PUBLICATION_TARGET} discovery failed" \
      cargo test --locked -p quervant-distributed --all-features \
      --test "$PUBLICATION_TARGET" -- --list --ignored
    publication_list="$captured_listing"
    if [[ "$mode" == "publication" ]]; then
      for name in "${PUBLICATION_TESTS[@]}"; do
        if [[ "$(grep -Fxc "${name}: test" <<< "$publication_list")" != "1" ]]; then
          test_fail MISSING_MANDATORY_CASE "${PUBLICATION_TARGET} is missing executable test ${name}"
        fi
      done
    else
      if [[ "$(grep -Fxc "${ACTIVE_PUBLICATION_TARGET_TEST}: test" <<< "$publication_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "${PUBLICATION_TARGET} is missing or duplicating executable Active test ${ACTIVE_PUBLICATION_TARGET_TEST}"
      fi
    fi
  fi
  log "verifying the crate-internal publication cases"
  discover_listing_or_fail "publication lib discovery failed" \
    cargo test --locked -p quervant-distributed --all-features \
    --lib -- --list --ignored
  g2_list="$captured_listing"
  if [[ "$mode" == "publication" ]]; then
    for name in "${PUBLICATION_G2_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "control::tests::publication_g2_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D04-G2 lib target is missing executable test ${name}"
      fi
    done
  fi
  if [[ "$mode" == "publication" || "$mode" == "activation-evidence-smoke" ]]; then
    if [[ "$(printf '%s\n' "${ACTIVATION_EVIDENCE_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-H2 activation evidence selection contains duplicate case names"
    fi
    if [[ "${#ACTIVATION_EVIDENCE_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-H2 activation evidence selection is empty"
    fi
    for name in "${ACTIVATION_EVIDENCE_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-H2 lib target is missing or duplicating executable test ${name}"
      fi
    done
    if [[ "$(grep -Fxc "${ACTIVATION_EVIDENCE_SMOKE_TEST}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D05-H2 lib target is missing or duplicating smoke case ${ACTIVATION_EVIDENCE_SMOKE_TEST}"
    fi
  fi
  if [[ "$mode" == "publication" ]]; then
    if [[ "$(printf '%s\n' "${ACTIVATION_TRANSITION_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-H3 activation transition selection contains duplicate case names"
    fi
    if [[ "${#ACTIVATION_TRANSITION_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-H3 activation transition selection is empty"
    fi
    for name in "${ACTIVATION_TRANSITION_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-H3 lib target is missing or duplicating executable test ${name}"
      fi
    done
  fi
  if [[ "$mode" == "publication" || "$mode" == "lifecycle-integration-smoke" ]]; then
    if [[ "$(printf '%s\n' "${LIFECYCLE_INTEGRATION_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-I lifecycle integration selection contains duplicate case names"
    fi
    if [[ "${#LIFECYCLE_INTEGRATION_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-I lifecycle integration selection is empty"
    fi
    for name in "${LIFECYCLE_INTEGRATION_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-I lib target is missing or duplicating executable test ${name}"
      fi
    done
    if [[ "$(grep -Fxc "${LIFECYCLE_INTEGRATION_SMOKE_TEST}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D05-I lib target is missing or duplicating smoke case ${LIFECYCLE_INTEGRATION_SMOKE_TEST}"
    fi
  fi
  if [[ "$mode" == "lifecycle-integration-smoke" ]]; then
    log "running the D05-I lifecycle integration smoke case serially"
    run_distributed_lib_exact "D05-I lifecycle integration smoke" "$LIFECYCLE_INTEGRATION_SMOKE_TEST" || exit $?
    log "D05-I lifecycle integration smoke passed"
    pass_exit "LIFECYCLE_INTEGRATION_SMOKE_PASSED"
  fi
  if [[ "$mode" == "publication" || "$mode" == "host-smoke" || "$mode" == "activation-evidence-smoke" ]]; then
    if [[ "$(printf '%s\n' "${HOST_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G2 host selection contains duplicate case names"
    fi
    if [[ "${#HOST_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G2 host selection is empty"
    fi
    for name in "${HOST_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-G2 lib target is missing or duplicating executable test ${name}"
      fi
    done
    if [[ "$(printf '%s\n' "${HOST_PROCESS_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G2 host process selection contains duplicate case names"
    fi
    if [[ "${#HOST_PROCESS_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G2 host process selection is empty"
    fi
    log "verifying ${HOST_PROCESS_TARGET} has every executable host case"
    discover_listing_or_fail "${HOST_PROCESS_TARGET} discovery failed" \
      cargo test --locked -p quervant-distributed --all-features \
      --test "$HOST_PROCESS_TARGET" -- --list --ignored
    host_process_list="$captured_listing"
    for name in "${HOST_PROCESS_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$host_process_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-G2 ${HOST_PROCESS_TARGET} target is missing or duplicating executable test ${name}"
      fi
    done
    log "building production host binaries"
    if run_sanitized cargo build --locked -p quervant-distributed --all-features --bins; then
      :
    else
      status=$?
      unknown_fail BUILD_FAILED "$status" "production host binary build failed with status ${status}"
    fi
  fi
  log "verifying the crate-internal D04-I cross-component cases"
  for name in "${PUBLICATION_I_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "control::tests::publication_g2_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D04-I lib target is missing executable test ${name}"
    fi
  done
  if [[ "$(grep -Fxc "${PUBLICATION_I_SMOKE_TEST}: test" <<< "$g2_list")" != "1" ]]; then
    test_fail MISSING_OR_DUPLICATE_CASE "D04-I lib target is missing the integration smoke case"
  fi
  if [[ "$mode" == "publication" || "$mode" == "active-smoke" ]]; then
    if [[ "$(printf '%s\n' "${ACTIVE_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-H Active selection contains duplicate case names"
    fi
    if [[ "${#ACTIVE_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-H Active selection is empty"
    fi
    for name in "${ACTIVE_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-H lib target is missing or duplicating executable test ${name}"
      fi
    done
  fi
  if [[ "$mode" == "activation-evidence-smoke" ]]; then
    log "running the D05-H2 activation evidence smoke case serially"
    run_distributed_lib_exact "D05-H2 activation evidence smoke" "$ACTIVATION_EVIDENCE_SMOKE_TEST" || exit $?
    log "D05-H2 activation evidence smoke passed"
    pass_exit "ACTIVATION_EVIDENCE_SMOKE_PASSED"
  fi
  if [[ "$mode" == "active-smoke" ]]; then
    log "running the D05-H Active publication target case serially"
    run_distributed_test_exact "D05-H active publication" "$PUBLICATION_TARGET" "$ACTIVE_PUBLICATION_TARGET_TEST" || exit $?
    for name in "${ACTIVE_REAL_LIB_TESTS[@]}"; do
      run_distributed_lib_exact "D05-H Active" "$name" || exit $?
    done
    log "D05-H Active smoke passed"
    pass_exit "ACTIVE_SMOKE_PASSED"
  fi
  if [[ "$mode" == "reader-smoke" ]]; then
    if [[ "$(printf '%s\n' "${READER_SMOKE_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-C reader smoke selection contains duplicate case names"
    fi
    if [[ "${#READER_SMOKE_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-C reader smoke selection is empty"
    fi
    for name in "${READER_SMOKE_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-C lib target is missing or duplicating reader smoke case ${name}"
      fi
      run_distributed_lib_exact "D05-C reader smoke" "$name"
    done
    log "D05-C reader smoke passed"
    pass_exit "MODE_PASSED"
  fi
  if [[ "$mode" == "writer-smoke" ]]; then
    if [[ "$(printf '%s\n' "${WRITER_SMOKE_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-F writer smoke selection contains duplicate case names"
    fi
    if [[ "${#WRITER_SMOKE_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-F writer smoke selection is empty"
    fi
    for name in "${WRITER_SMOKE_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-F lib target is missing or duplicating writer smoke case ${name}"
      fi
      run_distributed_lib_exact "D05-F writer smoke" "$name"
    done
    log "D05-F writer smoke passed"
    pass_exit "MODE_PASSED"
  fi
  if [[ "$mode" == "writer-f2-smoke" ]]; then
    if [[ "$(printf '%s\n' "${WRITER_F2_SMOKE_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-F2 writer smoke selection contains duplicate case names"
    fi
    if [[ "${#WRITER_F2_SMOKE_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-F2 writer smoke selection is empty"
    fi
    for name in "${WRITER_F2_SMOKE_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-F2 lib target is missing or duplicating writer smoke case ${name}"
      fi
      run_distributed_lib_exact "D05-F2 writer smoke" "$name"
    done
    log "D05-F2 writer smoke passed"
    pass_exit "MODE_PASSED"
  fi
  if [[ "$mode" == "lifecycle-smoke" ]]; then
    if [[ "$(printf '%s\n' "${LIFECYCLE_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G lifecycle selection contains duplicate case names"
    fi
    if [[ "${#LIFECYCLE_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G lifecycle selection is empty"
    fi
    for name in "${LIFECYCLE_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-G lib target is missing or duplicating executable test ${name}"
      fi
    done
    for name in "${LIFECYCLE_REAL_LIB_TESTS[@]}"; do
      run_distributed_lib_exact "D05-G lifecycle smoke" "$name"
    done
    log "D05-G lifecycle smoke passed"
    pass_exit "LIFECYCLE_SMOKE_PASSED"
  fi
  if [[ "$mode" == "host-smoke" ]]; then
    if [[ "$(printf '%s\n' "${HOST_SMOKE_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G2 host smoke selection contains duplicate case names"
    fi
    if [[ "${#HOST_SMOKE_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G2 host smoke selection is empty"
    fi
    for name in "${HOST_SMOKE_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-G2 lib target is missing or duplicating host smoke case ${name}"
      fi
    done
    for name in "${HOST_SMOKE_TESTS[@]}"; do
      run_distributed_lib_exact "D05-G2 host smoke" "$name" || exit $?
    done
    log "D05-G2 host smoke passed"
    pass_exit "HOST_SMOKE_PASSED"
  fi
  if [[ "$mode" == "publication-smoke" ]]; then
    log "running the D04-I R2 integration smoke case serially"
    run_distributed_lib_exact "D04-I integration smoke" "$PUBLICATION_I_SMOKE_TEST" || exit $?
    log "D04-I integration smoke passed"
    pass_exit "MODE_PASSED"
  fi
  if [[ "$mode" == "authority-smoke" ]]; then
    if [[ "$(grep -Fxc "${PUBLICATION_SERVICE_SMOKE_TEST}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D05-E lib target is missing or duplicating ${PUBLICATION_SERVICE_SMOKE_TEST}"
    fi
    run_distributed_lib_exact "D05-E authority smoke" "$PUBLICATION_SERVICE_SMOKE_TEST" || exit $?
    log "D05-E authority smoke passed"
    pass_exit "MODE_PASSED"
  fi
  if [[ "$mode" == "authority-rpc-smoke" || "$mode" == "publication" ]]; then
    if [[ "$(printf '%s\n' "${AUTHORITY_RPC_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-E2 Authority RPC selection contains duplicate case names"
    fi
    if [[ "${#AUTHORITY_RPC_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-E2 Authority RPC selection is empty"
    fi
    for name in "${AUTHORITY_RPC_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-E2 lib target is missing or duplicating executable test ${name}"
      fi
    done
  fi
  if [[ "$mode" == "publication" || "$mode" == "lifecycle-smoke" ]]; then
    if [[ "$(printf '%s\n' "${LIFECYCLE_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G lifecycle selection contains duplicate case names"
    fi
    if [[ "${#LIFECYCLE_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      test_fail INVALID_CASE_SELECTION "D05-G lifecycle selection is empty"
    fi
    for name in "${LIFECYCLE_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        test_fail MISSING_OR_DUPLICATE_CASE "D05-G lib target is missing or duplicating executable test ${name}"
      fi
    done
  fi
  if [[ "$mode" == "authority-rpc-smoke" ]]; then
    for name in "${AUTHORITY_RPC_REAL_LIB_TESTS[@]}"; do
      run_distributed_lib_exact "D05-E2 Authority RPC smoke" "$name" || exit $?
    done
    log "D05-E2 Authority RPC smoke passed"
    pass_exit "MODE_PASSED"
  fi
  # D05-C reader cases are discovered from the same crate-internal lib binary.
  # An empty, missing or duplicated selection is a failure, never a skip.
  if [[ "$(printf '%s\n' "${READER_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
    test_fail INVALID_CASE_SELECTION "D05-C reader selection contains duplicate case names"
  fi
  if [[ "${#READER_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    test_fail INVALID_CASE_SELECTION "D05-C reader selection is empty"
  fi
  for name in "${READER_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "local::reader_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D05-C lib target is missing or duplicating executable test ${name}"
    fi
  done
  if [[ "$(printf '%s\n' "${WRITER_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
    test_fail INVALID_CASE_SELECTION "D05-F writer selection contains duplicate case names"
  fi
  if [[ "${#WRITER_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    test_fail INVALID_CASE_SELECTION "D05-F writer selection is empty"
  fi
  for name in "${WRITER_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "local::writer_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D05-F lib target is missing or duplicating executable test ${name}"
    fi
  done
  publication_selected_non_active="$(extract_listed_cases "$publication_list" \
    | grep -Fxv -- "$ACTIVE_PUBLICATION_TARGET_TEST" || true)"
  require_unique_selection "${PUBLICATION_TARGET} non-Active selection" "$publication_selected_non_active"
  g2_selected="$(select_listed_substring "$g2_list" publication_g2_real_)"
  require_unique_selection "D04-G2 lib selection" "$g2_selected"
  i_selected="$(select_listed_substring "$g2_list" publication_i_real_)"
  require_unique_selection "D04-I lib selection" "$i_selected"
  log "running ${PUBLICATION_TARGET} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  run_distributed_target_proof "${PUBLICATION_TARGET}" "$PUBLICATION_TARGET" \
    "$publication_selected_non_active" --skip "$ACTIVE_PUBLICATION_TARGET_TEST"
  log "running the D05-H Active publication target case serially"
  run_distributed_test_exact "D05-H active publication" "$PUBLICATION_TARGET" "$ACTIVE_PUBLICATION_TARGET_TEST" || exit $?
  log "running the D04-G2 publication cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  run_distributed_lib_proof "D04-G2 publication cases" "$g2_selected" publication_g2_real_
  log "running the D04-I cross-component cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  run_distributed_lib_proof "D04-I cross-component cases" "$i_selected" publication_i_real_
  if [[ "$(printf '%s\n' "${PUBLICATION_SERVICE_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
    test_fail INVALID_CASE_SELECTION "D05-E selection contains duplicate case names"
  fi
  if [[ "${#PUBLICATION_SERVICE_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    test_fail INVALID_CASE_SELECTION "D05-E selection is empty"
  fi
  for name in "${PUBLICATION_SERVICE_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D05-E lib target is missing or duplicating executable test ${name}"
    fi
  done
  log "running the D05-E publication-service cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${PUBLICATION_SERVICE_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-E publication service" "$name" || exit $?
  done
  log "running the D05-E2 Authority RPC cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${AUTHORITY_RPC_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-E2 Authority RPC" "$name" || exit $?
  done
  log "running the D05-C reader cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${READER_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-C reader" "local::reader_real::${name}"
  done
  log "running the D05-F writer cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${WRITER_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-F writer" "local::writer_real::${name}"
  done
  if [[ "$(printf '%s\n' "${WRITER_F2_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
    test_fail INVALID_CASE_SELECTION "D05-F2 writer selection contains duplicate case names"
  fi
  if [[ "${#WRITER_F2_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    test_fail INVALID_CASE_SELECTION "D05-F2 writer selection is empty"
  fi
  for name in "${WRITER_F2_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "local::writer_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
      test_fail MISSING_OR_DUPLICATE_CASE "D05-F2 lib target is missing or duplicating executable test ${name}"
    fi
  done
  log "running the D05-F2 writer cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${WRITER_F2_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-F2 writer" "local::writer_real::${name}"
  done
  log "running the D05-G lifecycle RPC cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${LIFECYCLE_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-G lifecycle" "$name"
  done
  log "running the D05-G2 host cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${HOST_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-G2 host" "$name"
  done
  for name in "${HOST_PROCESS_TESTS[@]}"; do
    run_distributed_test_exact "D05-G2 host process" "$HOST_PROCESS_TARGET" "$name"
  done
  log "running the D05-H Active lib cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${ACTIVE_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-H Active" "$name" || exit $?
  done
  log "running the D05-H2 activation evidence real cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${ACTIVATION_EVIDENCE_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-H2 activation evidence" "$name" || exit $?
  done
  log "running the D05-H3 activation transition real cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${ACTIVATION_TRANSITION_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-H3 activation transition" "$name" || exit $?
  done
  log "D04-P2/D04-D/D04-E/D04-G2/D04-I/D05-C/D05-E/D05-F publication and writer acceptance passed"
  log "D05-G lifecycle RPC acceptance passed"
  log "D05-G2 host acceptance passed"
  pass_exit "PUBLICATION_ACCEPTANCE_PASSED"
fi

if [[ "$mode" == "credential-smoke" ]]; then
  discover_target_listing objectstore "$CREDENTIAL_TARGET"
  require_pinned_listing_names "$CREDENTIAL_TARGET" "$discovered_target_listing" "$SMOKE_FILTER"
  expected_execution_cases="$(select_listed_substring "$discovered_target_listing" "$SMOKE_FILTER")"
  require_unique_selection "${CREDENTIAL_TARGET} smoke selection" "$expected_execution_cases"
  if run_target "$CREDENTIAL_TARGET" "$SMOKE_FILTER"; then
    :
  else
    status=$?
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${CREDENTIAL_TARGET} ${SMOKE_FILTER} failed with status ${status}"
  fi
  log "D04-B credential smoke passed"
  pass_exit "MODE_PASSED"
fi

if [[ "$mode" == "credential-boundary-smoke" ]]; then
  discover_target_listing objectstore "$CREDENTIAL_TARGET"
  require_pinned_listing_names "$CREDENTIAL_TARGET" "$discovered_target_listing" \
    "$IAM_FILTER" "$BYPASS_FILTER"
  expected_execution_cases="$IAM_FILTER"
  if run_target "$CREDENTIAL_TARGET" --exact "$IAM_FILTER"; then
    :
  else
    status=$?
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${CREDENTIAL_TARGET} ${IAM_FILTER} failed with status ${status}"
  fi
  expected_execution_cases="$BYPASS_FILTER"
  if run_target "$CREDENTIAL_TARGET" --exact "$BYPASS_FILTER"; then
    :
  else
    status=$?
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${CREDENTIAL_TARGET} ${BYPASS_FILTER} failed with status ${status}"
  fi
  log "D04-B credential boundary smoke passed"
  pass_exit "MODE_PASSED"
fi

if [[ "$mode" == "core-preparation-smoke" ]]; then
  require_core_case "$CORE_PREPARATION_TARGET" "$CORE_SMOKE_FILTER"
  expected_execution_cases="$CORE_SMOKE_FILTER"
  if run_core_target "$CORE_PREPARATION_TARGET" --exact "$CORE_SMOKE_FILTER"; then
    :
  else
    status=$?
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${CORE_PREPARATION_TARGET} ${CORE_SMOKE_FILTER} failed with status ${status}"
  fi
  log "D04-F core preparation smoke passed"
  pass_exit "MODE_PASSED"
fi

if [[ "$mode" == "metadata-smoke" ]]; then
  require_pinned_protoc
  require_distributed_case "$METADATA_TARGET" "$METADATA_SMOKE_FILTER"
  expected_execution_cases="$METADATA_SMOKE_FILTER"
  if run_distributed_target "$METADATA_TARGET" --exact "$METADATA_SMOKE_FILTER"; then
    :
  else
    status=$?
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${METADATA_TARGET} ${METADATA_SMOKE_FILTER} failed with status ${status}"
  fi
  log "D04-G1 publication metadata smoke passed"
  pass_exit "MODE_PASSED"
fi

if [[ "$mode" == "standalone-counter-regression" ]]; then
  # The whole ignored target runs once so the ordinary output shows every
  # executing body, including the three exact cold-transfer totals.
  for name in "${STANDALONE_COUNTER_TESTS[@]}"; do
    require_core_case "$STANDALONE_COUNTER_TARGET" "$name"
  done
  expected_execution_cases="$(extract_listed_cases "$discovered_target_listing")"
  require_unique_selection "${STANDALONE_COUNTER_TARGET} selection" "$expected_execution_cases"
  if run_core_target "$STANDALONE_COUNTER_TARGET"; then
    :
  else
    status=$?
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${STANDALONE_COUNTER_TARGET} failed with status ${status}"
  fi
  log "PERF-07-E/F/H standalone transfer-counter regression passed"
  pass_exit "MODE_PASSED"
fi

discover_target_listing objectstore "$CONDITIONAL_TARGET"
require_pinned_listing_names "$CONDITIONAL_TARGET" "$discovered_target_listing" \
  "${CONDITIONAL_TESTS[@]}"
expected_execution_cases="$(extract_listed_cases "$discovered_target_listing")"
require_unique_selection "${CONDITIONAL_TARGET} selection" "$expected_execution_cases"
if run_target "$CONDITIONAL_TARGET"; then
  :
else
  status=$?
  unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${CONDITIONAL_TARGET} failed with status ${status}"
fi
discover_target_listing objectstore "$CREDENTIAL_TARGET"
require_pinned_listing_names "$CREDENTIAL_TARGET" "$discovered_target_listing" \
  "${CREDENTIAL_TESTS[@]}"
expected_execution_cases="$(extract_listed_cases "$discovered_target_listing")"
require_unique_selection "${CREDENTIAL_TARGET} selection" "$expected_execution_cases"
if run_target "$CREDENTIAL_TARGET"; then
  :
else
  status=$?
  unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${CREDENTIAL_TARGET} failed with status ${status}"
fi
discover_target_listing core "$CORE_PREPARATION_TARGET"
require_pinned_listing_names "$CORE_PREPARATION_TARGET" "$discovered_target_listing" \
  "${CORE_PREPARATION_TESTS[@]}"
expected_execution_cases="$(extract_listed_cases "$discovered_target_listing")"
require_unique_selection "${CORE_PREPARATION_TARGET} selection" "$expected_execution_cases"
if run_core_target "$CORE_PREPARATION_TARGET"; then
  :
else
  status=$?
  unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${CORE_PREPARATION_TARGET} failed with status ${status}"
fi
require_pinned_protoc
for name in "${METADATA_TESTS[@]}"; do
  require_distributed_case "$METADATA_TARGET" "$name"
done
expected_execution_cases="$(extract_listed_cases "$discovered_target_listing")"
require_unique_selection "${METADATA_TARGET} selection" "$expected_execution_cases"
if run_distributed_target "$METADATA_TARGET"; then
  :
else
  status=$?
  unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${METADATA_TARGET} failed with status ${status}"
fi
discover_target_listing core "$STANDALONE_REMOTE_TARGET"
require_pinned_listing_names "$STANDALONE_REMOTE_TARGET" "$discovered_target_listing" \
  "${STANDALONE_REMOTE_TESTS[@]}"
expected_execution_cases="$(extract_listed_cases "$discovered_target_listing")"
require_unique_selection "${STANDALONE_REMOTE_TARGET} selection" "$expected_execution_cases"
if run_core_target "$STANDALONE_REMOTE_TARGET"; then
  :
else
  status=$?
  unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${STANDALONE_REMOTE_TARGET} failed with status ${status}"
fi
log "D04 conditional-update, credential-isolation, core external-preparation, publication-metadata and standalone remote real-RustFS acceptance passed"
log "D04_ACCEPTANCE_PASSED"
pass_exit "D04_ACCEPTANCE_PASSED"
