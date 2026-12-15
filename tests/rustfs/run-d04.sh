#!/usr/bin/env bash
#
# D04 fail-closed real-RustFS runner.
#
# Runs the D04-A conditional-update suite and the D04-B provider-enforced
# credential-isolation suite against a complete externally supplied
# QUERVANT_RUSTFS_* configuration without owning or deleting that service.
# Otherwise starts the existing digest-pinned RustFS 1.0.7 compose fixture
# under a unique project, exports disposable root credentials and removes only
# its own project/volume. Missing infrastructure or a failed test is a non-zero
# failure, never a SKIP-success.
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
set -euo pipefail

readonly SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly COMPOSE_FILE="${SCRIPT_DIR}/compose.yaml"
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
  perf07e_rf01_real_rustfs_postings_detail_lifecycle
  perf07f_rf01_real_rustfs_bounded_execution_lifecycle
  perf07h_rf01_real_rustfs_sort_bound_lifecycle
)
readonly CORE_SMOKE_FILTER="real::r01_verification_and_exact_reopen_on_real_services"
readonly METADATA_SMOKE_FILTER="metadata_real_r01_creates_exact_intent_and_history_on_real_services"
readonly SMOKE_FILTER="r01_authority_pointer_and_absence"
readonly IAM_FILTER="r06_iam_administration_denied"
readonly BYPASS_FILTER="r07_bypass_routes_denied"

log() { printf '[rustfs-d04] %s\n' "$*"; }
fail() {
  printf '[rustfs-d04] ERROR: %s\n' "$*" >&2
  exit 1
}

if [[ "$#" -gt 1 ]]; then
  fail "usage: $0 [--credential-smoke|--credential-boundary-smoke|--core-preparation-smoke|--metadata-smoke|--standalone-counter-regression|--publication|--publication-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke]"
fi
case "${1:-}" in
  "")
    mode="full"
    ;;
  --credential-smoke)
    mode="credential-smoke"
    ;;
  --credential-boundary-smoke)
    mode="credential-boundary-smoke"
    ;;
  --core-preparation-smoke)
    mode="core-preparation-smoke"
    ;;
  --metadata-smoke)
    mode="metadata-smoke"
    ;;
  --standalone-counter-regression)
    mode="standalone-counter-regression"
    ;;
  --publication)
    mode="publication"
    ;;
  --publication-smoke)
    mode="publication-smoke"
    ;;
  --authority-smoke)
    mode="authority-smoke"
    ;;
  --authority-rpc-smoke)
    mode="authority-rpc-smoke"
    ;;
  --reader-smoke)
    mode="reader-smoke"
    ;;
  --writer-smoke)
    mode="writer-smoke"
    ;;
  --writer-f2-smoke)
    mode="writer-f2-smoke"
    ;;
  *)
    fail "usage: $0 [--credential-smoke|--credential-boundary-smoke|--core-preparation-smoke|--metadata-smoke|--standalone-counter-regression|--publication|--publication-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke]"
    ;;
esac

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

cleanup() {
  if [[ -n "$readiness_config" ]]; then
    rm -f "$readiness_config"
  fi
  if [[ "$owned_project" == "1" && -n "$runtime" && -n "$project" ]]; then
    log "stopping and removing only the owned RustFS project ${project}"
    "$runtime" compose -p "$project" -f "$COMPOSE_FILE" down -v --remove-orphans >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

if [[ "$present" -gt 0 && "$missing" -gt 0 ]]; then
  fail "partial QUERVANT_RUSTFS_* configuration: supply all five variables or none"
fi

if [[ "$present" -eq 0 ]]; then
  if command -v podman >/dev/null 2>&1; then
    runtime=podman
  elif command -v docker >/dev/null 2>&1; then
    runtime=docker
  else
    fail "no container runtime (podman/docker) available for the owned RustFS fixture"
  fi

  project="quervant-d04-rustfs-$$-$(date +%s)"
  port="${RUSTFS_PORT:-$((20000 + RANDOM % 20000))}"
  console_port="${RUSTFS_CONSOLE_PORT:-$((port + 1))}"
  export RUSTFS_PORT="$port"
  export RUSTFS_CONSOLE_PORT="$console_port"
  export RUSTFS_ACCESS_KEY="quervant-d04-access-$$"
  # A fresh 256-bit secret from Python's standard library; never derived from
  # a timestamp/PID/counter and never placed on a command line or in a log.
  if ! fixture_secret="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"; then
    fail "could not generate a private owned-fixture secret"
  fi
  if [[ ! "$fixture_secret" =~ ^[0-9a-f]{64}$ ]]; then
    fail "could not generate a private owned-fixture secret"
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
    fail "owned RustFS fixture compose startup failed"
  fi
else
  log "using the supplied external RustFS service without owning or deleting it"
fi

# Credentials must never appear on a command line, so the signed readiness
# probe reads them from a mode-0600 temporary curl config.
readiness_config="$(umask 077 && mktemp)"
curl_escape() {
  local value="$1"
  value="${value//\\/\\\\}"
  value="${value//\"/\\\"}"
  printf '%s' "$value"
}
printf 'silent\nshow-error\nmax-time = 5\nretry = 0\nuser = "%s"\naws-sigv4 = "%s"\nurl = "%s/"\n' \
  "$(curl_escape "${QUERVANT_RUSTFS_ACCESS_KEY}:${QUERVANT_RUSTFS_SECRET_KEY}")" \
  "$(curl_escape "aws:amz:${QUERVANT_RUSTFS_REGION}:s3")" \
  "$(curl_escape "${QUERVANT_RUSTFS_ENDPOINT}")" > "$readiness_config"

log "waiting for the S3 API health and authenticated readiness"
ready=0
for _ in $(seq 1 90); do
  # `/health` can report liveness before storage/IAM quorum is available, so an
  # authenticated request must also succeed before tests may interpret denials.
  if curl -fsS "${QUERVANT_RUSTFS_ENDPOINT}/health" >/dev/null 2>&1 \
    && curl --config "$readiness_config" >/dev/null 2>&1; then
    ready=1
    break
  fi
  sleep 1
done
if [[ "$ready" != "1" ]]; then
  fail "RustFS did not reach authenticated readiness at ${QUERVANT_RUSTFS_ENDPOINT}"
fi

if [[ ! -d "${SCRIPT_DIR}/../../crates/quervant-objectstore" ]]; then
  fail "objectstore test sources are unavailable"
fi

run_target() {
  local target="$1"
  shift
  log "running ${target} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  cargo test --locked -p quervant-objectstore --features s3 --test "$target" -- \
    --ignored --test-threads=1 "$@"
}

run_core_target() {
  local target="$1"
  shift
  log "running core ${target} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  cargo test --locked -p quervant-core --all-features --test "$target" -- \
    --ignored --test-threads=1 "$@"
}

# Discover one exact core case; a missing runtime, build or test is a failure,
# never a passing skip.
require_core_case() {
  local target="$1"
  local name="$2"
  local listing
  log "verifying ${target} has executable test ${name}"
  if ! listing="$(cargo test --locked -p quervant-core --all-features --test "$target" -- --list --ignored)"; then
    fail "${target} discovery failed"
  fi
  if ! grep -Fxq "${name}: test" <<< "$listing"; then
    fail "${target} is missing executable test ${name}"
  fi
}

run_distributed_target() {
  local target="$1"
  shift
  # The real-provider metadata future is large; keep an explicit bounded stack
  # instead of relying on the harness default. This is a harness resource bound.
  export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"
  log "running distributed ${target} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  cargo test --locked -p quervant-distributed --all-features --test "$target" -- \
    --ignored --test-threads=1 "$@"
}

# Discover one exact Distributed case; a missing runtime, build or test is a
# failure, never a passing skip.
require_distributed_case() {
  local target="$1"
  local name="$2"
  local listing
  log "verifying ${target} has executable test ${name}"
  if ! listing="$(cargo test --locked -p quervant-distributed --all-features --test "$target" -- --list --ignored)"; then
    fail "${target} discovery failed"
  fi
  if ! grep -Fxq "${name}: test" <<< "$listing"; then
    fail "${target} is missing executable test ${name}"
  fi
}

# Resolve and check the pinned vendored protoc before a Distributed target.
require_pinned_protoc() {
  local resolved
  log "resolving and checking the pinned vendored protoc"
  if ! cargo fetch --locked >/dev/null 2>&1; then
    fail "cargo fetch --locked failed while resolving the pinned vendored protoc"
  fi
  if ! resolved="$(python3 tests/etcd/protoc-path.py)"; then
    fail "could not resolve the pinned vendored protoc"
  fi
  if [[ -n "${PROTOC:-}" ]] && [[ "$(realpath "$PROTOC")" != "$(realpath "$resolved")" ]]; then
    fail "ambient PROTOC is not the pinned vendored binary"
  fi
  export PROTOC="$resolved"
  if [[ "$("$PROTOC" --version)" != "libprotoc 31.1" ]]; then
    fail "unexpected pinned protoc version"
  fi
}

# Execute one discovered ignored crate-internal case exactly once and require
# ordinary Cargo output to report exactly one passed and zero failed tests. A
# successful Cargo exit that selected or executed no case is a failure, never a
# passing skip.
run_distributed_lib_exact() {
  local label="$1"
  local name="$2"
  local output status=0 passed failed
  log "running ${label} ${name} serially"
  output="$(cargo test --locked -p quervant-distributed --all-features --lib -- \
    --ignored --test-threads=1 --exact "$name" 2>&1)" || status=$?
  printf '%s\n' "$output"
  if [[ "$status" -ne 0 ]]; then
    fail "${label} ${name} failed with status ${status}"
  fi
  passed="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. \([0-9][0-9]*\) passed; \([0-9][0-9]*\) failed;.*/\1/p' \
    | tail -n 1)"
  failed="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. [0-9][0-9]* passed; \([0-9][0-9]*\) failed;.*/\1/p' \
    | tail -n 1)"
  if [[ "$passed" != 1 || "$failed" != 0 ]]; then
    fail "${label} ${name} executed ${passed:-0} passed / ${failed:-0} failed; expected exactly 1 passed and 0 failed"
  fi
}

if [[ "$mode" == "publication" || "$mode" == "publication-smoke" || "$mode" == "authority-smoke" || "$mode" == "authority-rpc-smoke" || "$mode" == "reader-smoke" || "$mode" == "writer-smoke" || "$mode" == "writer-f2-smoke" ]]; then
  # The combined owned-etcd + real-provider target polls a large orchestration
  # future; keep a bounded, explicit test-thread stack rather than relying on
  # the harness default.
  export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"
  require_pinned_protoc
  if [[ "$mode" == "publication" ]]; then
    log "verifying ${PUBLICATION_TARGET} has every executable case"
    if ! publication_list="$(cargo test --locked -p quervant-distributed --all-features \
      --test "$PUBLICATION_TARGET" -- --list --ignored)"; then
      fail "${PUBLICATION_TARGET} discovery failed"
    fi
    for name in "${PUBLICATION_TESTS[@]}"; do
      if ! grep -Fq "${name}: test" <<< "$publication_list"; then
        fail "${PUBLICATION_TARGET} is missing executable test ${name}"
      fi
    done
  fi
  log "verifying the crate-internal publication cases"
  if ! g2_list="$(cargo test --locked -p quervant-distributed --all-features \
    --lib -- --list --ignored)"; then
    fail "publication lib discovery failed"
  fi
  if [[ "$mode" == "publication" ]]; then
    for name in "${PUBLICATION_G2_LIB_TESTS[@]}"; do
      if ! grep -Fq "${name}: test" <<< "$g2_list"; then
        fail "D04-G2 lib target is missing executable test ${name}"
      fi
    done
  fi
  log "verifying the crate-internal D04-I cross-component cases"
  for name in "${PUBLICATION_I_REAL_LIB_TESTS[@]}"; do
    if ! grep -Fq "${name}: test" <<< "$g2_list"; then
      fail "D04-I lib target is missing executable test ${name}"
    fi
  done
  if ! grep -Fq "${PUBLICATION_I_SMOKE_TEST}: test" <<< "$g2_list"; then
    fail "D04-I lib target is missing the integration smoke case"
  fi
  if [[ "$mode" == "reader-smoke" ]]; then
    if [[ "$(printf '%s\n' "${READER_SMOKE_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      fail "D05-C reader smoke selection contains duplicate case names"
    fi
    if [[ "${#READER_SMOKE_TESTS[@]}" -eq 0 ]]; then
      fail "D05-C reader smoke selection is empty"
    fi
    for name in "${READER_SMOKE_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        fail "D05-C lib target is missing or duplicating reader smoke case ${name}"
      fi
      run_distributed_lib_exact "D05-C reader smoke" "$name"
    done
    log "D05-C reader smoke passed"
    exit 0
  fi
  if [[ "$mode" == "writer-smoke" ]]; then
    if [[ "$(printf '%s\n' "${WRITER_SMOKE_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      fail "D05-F writer smoke selection contains duplicate case names"
    fi
    if [[ "${#WRITER_SMOKE_TESTS[@]}" -eq 0 ]]; then
      fail "D05-F writer smoke selection is empty"
    fi
    for name in "${WRITER_SMOKE_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        fail "D05-F lib target is missing or duplicating writer smoke case ${name}"
      fi
      run_distributed_lib_exact "D05-F writer smoke" "$name"
    done
    log "D05-F writer smoke passed"
    exit 0
  fi
  if [[ "$mode" == "writer-f2-smoke" ]]; then
    if [[ "$(printf '%s\n' "${WRITER_F2_SMOKE_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      fail "D05-F2 writer smoke selection contains duplicate case names"
    fi
    if [[ "${#WRITER_F2_SMOKE_TESTS[@]}" -eq 0 ]]; then
      fail "D05-F2 writer smoke selection is empty"
    fi
    for name in "${WRITER_F2_SMOKE_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        fail "D05-F2 lib target is missing or duplicating writer smoke case ${name}"
      fi
      run_distributed_lib_exact "D05-F2 writer smoke" "$name"
    done
    log "D05-F2 writer smoke passed"
    exit 0
  fi
  if [[ "$mode" == "publication-smoke" ]]; then
    log "running the D04-I R2 integration smoke case serially"
    if ! cargo test --locked -p quervant-distributed --all-features --lib -- \
      --ignored --test-threads=1 --exact "$PUBLICATION_I_SMOKE_TEST"; then
      fail "D04-I integration smoke case failed"
    fi
    log "D04-I integration smoke passed"
    exit 0
  fi
  if [[ "$mode" == "authority-smoke" ]]; then
    if [[ "$(grep -Fxc "${PUBLICATION_SERVICE_SMOKE_TEST}: test" <<< "$g2_list")" != "1" ]]; then
      fail "D05-E lib target is missing or duplicating ${PUBLICATION_SERVICE_SMOKE_TEST}"
    fi
    run_distributed_lib_exact "D05-E authority smoke" "$PUBLICATION_SERVICE_SMOKE_TEST" || exit $?
    log "D05-E authority smoke passed"
    exit 0
  fi
  if [[ "$mode" == "authority-rpc-smoke" || "$mode" == "publication" ]]; then
    if [[ "$(printf '%s\n' "${AUTHORITY_RPC_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
      fail "D05-E2 Authority RPC selection contains duplicate case names"
    fi
    if [[ "${#AUTHORITY_RPC_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
      fail "D05-E2 Authority RPC selection is empty"
    fi
    for name in "${AUTHORITY_RPC_REAL_LIB_TESTS[@]}"; do
      if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
        fail "D05-E2 lib target is missing or duplicating executable test ${name}"
      fi
    done
  fi
  if [[ "$mode" == "authority-rpc-smoke" ]]; then
    for name in "${AUTHORITY_RPC_REAL_LIB_TESTS[@]}"; do
      run_distributed_lib_exact "D05-E2 Authority RPC smoke" "$name" || exit $?
    done
    log "D05-E2 Authority RPC smoke passed"
    exit 0
  fi
  # D05-C reader cases are discovered from the same crate-internal lib binary.
  # An empty, missing or duplicated selection is a failure, never a skip.
  if [[ "$(printf '%s\n' "${READER_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
    fail "D05-C reader selection contains duplicate case names"
  fi
  if [[ "${#READER_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    fail "D05-C reader selection is empty"
  fi
  for name in "${READER_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "local::reader_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
      fail "D05-C lib target is missing or duplicating executable test ${name}"
    fi
  done
  if [[ "$(printf '%s\n' "${WRITER_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
    fail "D05-F writer selection contains duplicate case names"
  fi
  if [[ "${#WRITER_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    fail "D05-F writer selection is empty"
  fi
  for name in "${WRITER_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "local::writer_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
      fail "D05-F lib target is missing or duplicating executable test ${name}"
    fi
  done
  log "running ${PUBLICATION_TARGET} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  if ! cargo test --locked -p quervant-distributed --all-features --test "$PUBLICATION_TARGET" -- \
    --ignored --test-threads=1; then
    fail "${PUBLICATION_TARGET} failed"
  fi
  log "running the D04-G2 publication cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  if ! cargo test --locked -p quervant-distributed --all-features --lib -- \
    --ignored --test-threads=1 publication_g2_real_; then
    fail "D04-G2 publication cases failed"
  fi
  log "running the D04-I cross-component cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  if ! cargo test --locked -p quervant-distributed --all-features --lib -- \
    --ignored --test-threads=1 publication_i_real_; then
    fail "D04-I cross-component cases failed"
  fi
  if [[ "$(printf '%s\n' "${PUBLICATION_SERVICE_REAL_LIB_TESTS[@]}" | sort | uniq -d)" != "" ]]; then
    fail "D05-E selection contains duplicate case names"
  fi
  if [[ "${#PUBLICATION_SERVICE_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    fail "D05-E selection is empty"
  fi
  for name in "${PUBLICATION_SERVICE_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "${name}: test" <<< "$g2_list")" != "1" ]]; then
      fail "D05-E lib target is missing or duplicating executable test ${name}"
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
    fail "D05-F2 writer selection contains duplicate case names"
  fi
  if [[ "${#WRITER_F2_REAL_LIB_TESTS[@]}" -eq 0 ]]; then
    fail "D05-F2 writer selection is empty"
  fi
  for name in "${WRITER_F2_REAL_LIB_TESTS[@]}"; do
    if [[ "$(grep -Fxc "local::writer_real::${name}: test" <<< "$g2_list")" != "1" ]]; then
      fail "D05-F2 lib target is missing or duplicating executable test ${name}"
    fi
  done
  log "running the D05-F2 writer cases serially against ${QUERVANT_RUSTFS_ENDPOINT}"
  for name in "${WRITER_F2_REAL_LIB_TESTS[@]}"; do
    run_distributed_lib_exact "D05-F2 writer" "local::writer_real::${name}"
  done
  log "D04-P2/D04-D/D04-E/D04-G2/D04-I/D05-C/D05-E/D05-F publication and writer acceptance passed"
  exit 0
fi

if [[ "$mode" == "credential-smoke" ]]; then
  if ! run_target "$CREDENTIAL_TARGET" "$SMOKE_FILTER"; then
    fail "${CREDENTIAL_TARGET} ${SMOKE_FILTER} failed"
  fi
  log "D04-B credential smoke passed"
  exit 0
fi

if [[ "$mode" == "credential-boundary-smoke" ]]; then
  if ! run_target "$CREDENTIAL_TARGET" --exact "$IAM_FILTER"; then
    fail "${CREDENTIAL_TARGET} ${IAM_FILTER} failed"
  fi
  if ! run_target "$CREDENTIAL_TARGET" --exact "$BYPASS_FILTER"; then
    fail "${CREDENTIAL_TARGET} ${BYPASS_FILTER} failed"
  fi
  log "D04-B credential boundary smoke passed"
  exit 0
fi

if [[ "$mode" == "core-preparation-smoke" ]]; then
  require_core_case "$CORE_PREPARATION_TARGET" "$CORE_SMOKE_FILTER"
  if ! run_core_target "$CORE_PREPARATION_TARGET" --exact "$CORE_SMOKE_FILTER"; then
    fail "${CORE_PREPARATION_TARGET} ${CORE_SMOKE_FILTER} failed"
  fi
  log "D04-F core preparation smoke passed"
  exit 0
fi

if [[ "$mode" == "metadata-smoke" ]]; then
  require_pinned_protoc
  require_distributed_case "$METADATA_TARGET" "$METADATA_SMOKE_FILTER"
  if ! run_distributed_target "$METADATA_TARGET" --exact "$METADATA_SMOKE_FILTER"; then
    fail "${METADATA_TARGET} ${METADATA_SMOKE_FILTER} failed"
  fi
  log "D04-G1 publication metadata smoke passed"
  exit 0
fi

if [[ "$mode" == "standalone-counter-regression" ]]; then
  # The whole ignored target runs once so the ordinary output shows every
  # executing body, including the three exact cold-transfer totals.
  for name in "${STANDALONE_COUNTER_TESTS[@]}"; do
    require_core_case "$STANDALONE_COUNTER_TARGET" "$name"
  done
  if ! run_core_target "$STANDALONE_COUNTER_TARGET"; then
    fail "${STANDALONE_COUNTER_TARGET} failed"
  fi
  log "PERF-07-E/F/H standalone transfer-counter regression passed"
  exit 0
fi

if ! run_target "$CONDITIONAL_TARGET"; then
  fail "${CONDITIONAL_TARGET} failed"
fi
if ! run_target "$CREDENTIAL_TARGET"; then
  fail "${CREDENTIAL_TARGET} failed"
fi
if ! run_core_target "$CORE_PREPARATION_TARGET"; then
  fail "${CORE_PREPARATION_TARGET} failed"
fi
require_pinned_protoc
for name in "${METADATA_TESTS[@]}"; do
  require_distributed_case "$METADATA_TARGET" "$name"
done
if ! run_distributed_target "$METADATA_TARGET"; then
  fail "${METADATA_TARGET} failed"
fi
if ! run_core_target "$STANDALONE_REMOTE_TARGET"; then
  fail "${STANDALONE_REMOTE_TARGET} failed"
fi
log "D04 conditional-update, credential-isolation, core external-preparation, publication-metadata and standalone remote real-RustFS acceptance passed"
