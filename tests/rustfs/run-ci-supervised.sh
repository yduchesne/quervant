#!/usr/bin/env bash
# Supervised real-RustFS CI roster.  One outer supervisor owns the capped
# provider and worker from before image preparation through verified teardown;
# nested D04 and combined runners attach to the same reservation.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
SUPERVISOR="${REPO_ROOT}/tests/fixture/supervisor.py"

if [[ -z "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
  exec python3 "${SUPERVISOR}" exec --profile rustfs -- bash "${BASH_SOURCE[0]}" "$@"
fi
fixture_supervised=0
if [[ -n "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
  fixture_supervised=1
fi

readonly CASE_LOG_MAX_BYTES=65536
readonly CAPTURE_MAX_BYTES=1048576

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
artifact_dir=""
standalone_artifact_dir=""
standalone_artifact_identity=""
work=""
fixture_env_file=""
fixture_owner_token=""
case_log_overflow=0
temp_cleanup_failed=0
setup_failure_code=""
setup_cleanup_failed=0
declare -A DISCOVERY_DONE=()
declare -A DIRECT_LABELS_DONE=()

record_case() {
  local case_id="$1" status="$2" error_code="${3:-}" source="$4" context="${5:-}"
  [[ -n "$case_log" ]] || return 0
  local line existing
  line="$(printf '%s\t%s\t%s\t%s\t%s\n' \
    "$case_id" "$status" "$error_code" "$source" "$context")"
  existing="$(wc -c < "$case_log" 2>/dev/null || printf '65536')"
  if [[ "$existing" =~ ^[0-9]+$ ]] && (( existing + ${#line} > CASE_LOG_MAX_BYTES )); then
    case_log_overflow=1
    printf 'run-ci-supervised: private case evidence exceeds its byte bound\n' >&2
    return 0
  fi
  printf '%s\n' "$line" >> "$case_log"
}

append_case_log_text() {
  local text="$1" existing bytes
  existing="$(wc -c < "$case_log" 2>/dev/null || printf '65536')"
  bytes="$(printf '%s\n' "$text" | wc -c 2>/dev/null || printf '65536')"
  if [[ ! "$existing" =~ ^[0-9]+$ || ! "$bytes" =~ ^[0-9]+$ ]] \
    || (( existing + bytes > CASE_LOG_MAX_BYTES )); then
    case_log_overflow=1
    printf 'run-ci-supervised: private case evidence exceeds its byte bound\n' >&2
    return 1
  fi
  printf '%s\n' "$text" >> "$case_log"
}

usage_fail() {
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="INVALID_USAGE"
  result_exit=2
  exit 2
}

test_fail() {
  local reason="$1"
  shift
  printf 'run-ci-supervised: %s\n' "$*" >&2
  result_outcome="TEST_FAILURE"
  result_reason="$reason"
  result_exit=1
  exit 1
}

env_fail() {
  local reason="$1"
  shift
  printf 'run-ci-supervised: %s\n' "$*" >&2
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="$reason"
  result_exit=2
  exit 2
}

unknown_fail() {
  local reason="$1" code="$2"
  shift 2
  printf 'run-ci-supervised: %s\n' "$*" >&2
  if [[ "$code" -lt 1 || "$code" -gt 123 ]]; then
    reason="ABNORMAL_CHILD_EXIT"
    code=3
  fi
  result_outcome="UNKNOWN"
  result_reason="$reason"
  result_exit="$code"
  exit "$code"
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
  printf 'run-ci-supervised: %s\n' "$message" >&2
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
  printf 'run-ci-supervised: %s\n' "$message" >&2
  result_outcome="$outcome"
  result_reason="$reason"
  result_exit="$exit_code"
  exit "$exit_code"
}

fixture_phase() {
  local label="$1"
  if [[ "${fixture_supervised:-0}" != "1" ]]; then
    return 0
  fi
  python3 "${SUPERVISOR}" phase --capability "${QUERVANT_FIXTURE_CAPABILITY}" --label "$label"
}

fixture_guarded_command() {
  if [[ "${fixture_supervised:-0}" == "1" ]]; then
    python3 "${SUPERVISOR}" guarded \
      --capability "${QUERVANT_FIXTURE_CAPABILITY}" -- "$@"
  else
    "$@"
  fi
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
    unknown_fail OUTPUT_FILTER_FAILED 3 "sanitized output filter failed"
  fi
  if [[ "$child_status" -eq 122 ]]; then
    env_fail ADMISSION_CLOSED "fixture admission closed before command launch"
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
    printf 'run-ci-supervised: sanitized output filter failed (status %s)\n' "$filter_status" >&2
    return 1
  fi
  capture_filter_failed=0
  if [[ "$capture_child_status" -eq 122 ]]; then
    env_fail ADMISSION_CLOSED "fixture admission closed before command launch"
  fi
  return "$capture_child_status"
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
cleanup_noncase_temp_files() {
  local status=0
  if [[ -n "$work" ]]; then
    rm -rf -- "$work" || status=1
  fi
  return "$status"
}

fixture_cleanup() {
  local status=0
  if [[ "${fixture_supervised:-0}" == "1" ]]; then
    if [[ -n "${fixture_owner_token:-}" ]]; then
      if ! python3 "${SUPERVISOR}" stop --capability "${QUERVANT_FIXTURE_CAPABILITY}" \
        --owner-token "${fixture_owner_token}"; then
        status=1
      fi
    fi
    if [[ -n "${fixture_env_file:-}" ]]; then
      rm -f "${fixture_env_file}" || status=1
      [[ ! -e "${fixture_env_file}" && ! -L "${fixture_env_file}" ]] || status=1
    fi
    if ! python3 "${SUPERVISOR}" verify-cleanup --capability "${QUERVANT_FIXTURE_CAPABILITY}"; then
      status=1
    fi
  fi
  return "$status"
}

finish_exit() {
  local status=$?
  trap - EXIT
  set +e
  local cleanup_status=0
  fixture_cleanup || cleanup_status=$?
  cleanup_noncase_temp_files || cleanup_status=1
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
  if [[ "$cleanup_status" -ne 0 || "$temp_cleanup_failed" -ne 0 ]]; then
    if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
      record_case "fixture_cleanup" FAIL "CLEANUP_FAILED" "tests/rustfs/run-ci-supervised.sh" "owned fixture or temporary cleanup failed"
      cleanup_row_recorded=1
    fi
    printf 'run-ci-supervised: owned fixture or temporary cleanup failed\n' >&2
    if [[ "$outcome" == "PASS" ]]; then
      outcome="ENVIRONMENT_FAILURE"
      reason="CLEANUP_FAILED"
      exit_code=2
    fi
  fi
  if [[ -z "$artifact_dir" ]]; then
    if [[ "$cleanup_status" -ne 0 || "$temp_cleanup_failed" -ne 0 ]]; then
      printf 'run-ci-supervised: owned setup cleanup uncertain; residual may remain\n' >&2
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
    printf '%s\n' "run-ci-supervised: owned case evidence is missing or invalid" >&2
    local recovery_code=""
    local recovery_status=0
    if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
      if recovered_case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-ci-recovered.XXXXXX")"; then
        if ! chmod 600 "$recovered_case_log" \
          || ! recovered_case_log_identity="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" record-identity --path "$recovered_case_log")"; then
          recovered_case_log_identity=""
          cleanup_status=1
          setup_cleanup_failed=1
          printf 'run-ci-supervised: could not record recovered case evidence identity\n' >&2
        fi
      else
        recovered_case_log=""
      fi
    fi
    if [[ -n "$case_log" && -n "$case_log_identity" && -n "$recovered_case_log" && -n "$recovered_case_log_identity" ]]; then
      local -a recovery_args=(recover-cases --file "$case_log" --output "$recovered_case_log" --source tests/rustfs/run-ci-supervised.sh)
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
      printf 'run-ci-supervised: owned case evidence recovery failed; retaining established result\n' >&2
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
    --source tests/rustfs/run-ci-supervised.sh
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
  if [[ ( "$cleanup_status" -ne 0 || "$temp_cleanup_failed" -ne 0 ) && "$cleanup_row_recorded" -eq 0 ]]; then
    finalize_args+=(--cleanup-failure)
  fi
  local finalize_status=0
  python3 "${REPO_ROOT}/tests/qa/run_artifact.py" "${finalize_args[@]}" || finalize_status=$?
  exit "$finalize_status"
}

pinned_direct_cases() {
  local key="$1"
  case "$key" in
    s3_rustfs)
      printf '%s\n' \
        s01_concurrent_if_absent_single_winner \
        s02_concurrent_if_match_single_winner \
        s03_read_after_write_exact_bytes \
        s04_exact_ranged_read \
        s08_existing_identical_and_different \
        s09_rejects_oversize_before_network \
        s10_unqualified_endpoint_fails_closed \
        s11_delete_is_idempotent
      ;;
    proxy_rustfs)
      printf '%s\n' \
        h01_transparent_proxy_preserves_signed_cas_and_ranges \
        h02_truncated_ranged_response_is_a_typed_failure \
        h03_ranged_request_returning_200_is_rejected \
        h04_invalid_content_range_is_rejected \
        h06_transient_503_then_success
      ;;
    remote)
      printf '%s\n' \
        real::a3_r01_split_postings_rustfs_cold_reopen \
        real::rustfs_write_cold_open_query_and_restart \
        real::rustfs_ranged_segment_transfer_matches_whole \
        real::rustfs_stale_writer_cannot_overwrite_current \
        real::a5_r01_adaptive_postings_rustfs_cold_reopen
      ;;
    oracle)
      printf '%s\n' o01_o02_o03_o09_o10_real_rustfs
      ;;
    oracle_geo)
      printf '%s\n' o04_o05_o06_real_rustfs
      ;;
    g_a)
      printf '%s\n' ga_i07_real_rustfs_cold_bootstrap_typed_sort_and_warm_reread
      ;;
    g_b)
      printf '%s\n' \
        gb_r01_real_rustfs_cold_bootstrap_selected_access \
        perf07a_rf01_real_rustfs_multi_hit_cold_and_warm_projection \
        perf07b_rf01_real_rustfs_lexical_cold_and_warm \
        perf07c_rf01_real_rustfs_effective_live_pit_mutations \
        perf07d_rf01_real_rustfs_demand_cold_and_pit \
        perf07e_rf01_real_rustfs_postings_detail_lifecycle \
        perf07f_rf01_real_rustfs_bounded_execution_lifecycle \
        perf07h_rf01_real_rustfs_sort_bound_lifecycle
      ;;
    g_c)
      printf '%s\n' gc_r01_real_rustfs_cold_bootstrap_fused_query_and_warm_reuse
      ;;
    g_d)
      printf '%s\n' gd_r01_real_rustfs_cold_bootstrap_miss_and_present
      ;;
    perf_b1)
      printf '%s\n' b1_r01_cold_shared_ordinals_and_pit
      ;;
    m1)
      printf '%s\n' m1_v04_real_rustfs_batch_replay_and_generation_consistency
      ;;
    i_a)
      printf '%s\n' \
        r01_v3_cold_bootstrap_after_workspace_delete \
        r02_v3_batch_replay_after_restart \
        r03_v3_compaction_and_pit \
        r04_v3_missing_sidecar_fails_closed
      ;;
    i_b)
      printf '%s\n' \
        r01_v2_cold_bootstrap_after_workspace_delete \
        r02_v2_pit_and_compaction_across_generations \
        r03_withheld_segment_fails_closed \
        r04_failure_before_current_keeps_previous_generation \
        r05_uncached_reader_validates_remote_v2_segment \
        r06_repeated_cold_bootstrap_has_no_stale_certificate
      ;;
    m2)
      printf '%s\n' m2_v04_real_rustfs_patch_reopen_replay
      ;;
    m3)
      printf '%s\n' m3_t24_real_rustfs_delete_by_query_reopen_and_replay
      ;;
    m5)
      printf '%s\n' m5_t43_real_rustfs_mutation_qualification
      ;;
    remote_proxy)
      printf '%s\n' \
        h06_segment_transient_503_is_retried \
        h07_persistent_503_exhausts_attempts \
        h10_cas_applied_response_dropped_reconciles \
        h11_cas_blocked_then_timeout_requires_recovery \
        h12_concurrent_stale_writers_one_winner \
        h08_nontransient_403_is_not_retried \
        h09_cancel_during_delayed_get_publishes_nothing
      ;;
    crash_k0)
      printf '%s\n' \
        k01_crash_after_segment_before_state \
        k02_crash_after_state_before_manifest \
        k03_crash_after_manifest_before_current \
        k04_crash_after_cas_before_ack
      ;;
    crash_k05)
      printf '%s\n' k05_crash_during_partial_ranged_download
      ;;
    *)
      return 1
      ;;
  esac
}

validate_direct_proof() {
  local label="$1"
  local expected_text="$2"
  local -a expected_ids=()
  local expected_line
  while IFS= read -r expected_line; do
    [[ -n "$expected_line" ]] || continue
    expected_ids+=("$expected_line")
  done <<< "$expected_text"
  if [[ "${#expected_ids[@]}" -eq 0 ]]; then
    test_fail UNEXPECTED_CASE_COUNT "${label} has an empty expected case roster"
  fi
  local summary
  summary="$(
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
        ok_total=0; ok_unique=0; rows=0; other_lines=0
        while ((getline line < capture) > 0) {
          rows++
          if (line == "output sanitized: additional lines suppressed") { suppressed=1; continue }
          if (line ~ /^test result:/) {
            summary_seen++
            if (line ~ /^test result: (ok|FAILED)\. [0-9]+ passed; [0-9]+ failed; [0-9]+ ignored; [0-9]+ measured; [0-9]+ filtered out$/) {
              summary_complete++
              split(line, f, /[ .;]+/)
              summary_status=f[3]; summary_passed=f[4]+0; summary_failed=f[6]+0
              summary_ignored=f[8]+0; summary_measured=f[10]+0
            } else {
              malformed_summary=1
            }
            continue
          }
          if (line ~ /^test [A-Za-z0-9_.:-]+ \.\.\. (ok|FAILED|ignored)$/) {
            rest=line; sub(/^test /, "", rest); pos=index(rest, " ... ")
            id=substr(rest, 1, pos-1); status=substr(rest, pos+5)
            if (status=="ok") {
              ok_line[id]++; ok_total++
              if (!(id in seen_ok)) { seen_ok[id]=1; ok_names[++ok_unique]=id }
            } else if (status=="FAILED") { failed_line[id]++; failed_lines++ }
            else { ignored_line[id]++; ignored_lines++ }
            continue
          }
          if (line ~ /^test /) malformed_case=1
          else if (line != "") other_lines++
        }
        overall=1
        if (exp_dup) overall=0
        if (suppressed || malformed_case || malformed_summary || other_lines) overall=0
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
        printf "%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n", overall, exp_n, rows, ok_unique, ok_total, summary_seen, summary_complete, summary_passed, summary_failed, summary_ignored, summary_measured, suppressed, malformed_case, malformed_summary, other_lines
      }
    ' "${expected_ids[@]}"
  )"
  local -a f=()
  IFS=$'\t' read -r -a f <<< "$summary"
  local overall="${f[0]:-0}" exp_n="${f[1]:-0}" rows="${f[2]:-0}"
  local ok_unique="${f[3]:-0}" summary_passed="${f[7]:--1}" summary_failed="${f[8]:--1}"
  local suppressed="${f[11]:-0}" malformed_case="${f[12]:-0}" malformed_summary="${f[13]:-0}"
  if [[ "$overall" != "1" || "$exp_n" -le 0 || "$ok_unique" -ne "$exp_n" ]]; then
    printf 'run-ci-supervised: %s executed %s passed / %s failed; expected %s passed and 0 failed (rows=%s summary_passed=%s summary_failed=%s suppressed=%s malformed_case=%s malformed_summary=%s)\n' \
      "$label" "$ok_unique" "$summary_failed" "$exp_n" "$rows" \
      "$summary_passed" "$summary_failed" "$suppressed" "$malformed_case" "$malformed_summary" >&2
    test_fail UNEXPECTED_CASE_COUNT "${label} execution proof mismatch"
  fi
}

run_direct_case() {
  local label="$1"
  local roster_key="$2"
  shift 2
  local -a exec_cmd=("$@")
  if [[ ! "$label" =~ ^[A-Za-z0-9_.:-]{1,128}$ ]]; then
    test_fail INVALID_CASE_SELECTION "direct invocation label is invalid"
  fi
  if [[ -n "${DIRECT_LABELS_DONE[$label]:-}" ]]; then
    record_case "fixture_case_identity" FAIL "DUPLICATE_CASE_LABEL" \
      "tests/rustfs/run-ci-supervised.sh" "direct invocation label reused"
    test_fail DUPLICATE_CASE_LABEL "${label} direct invocation label was already used"
  fi
  DIRECT_LABELS_DONE["$label"]=1
  local -a before=()
  local target="" filter="" i=0
  while (( i < ${#exec_cmd[@]} )); do
    if [[ "${exec_cmd[$i]}" == "--" ]]; then break; fi
    before+=("${exec_cmd[$i]}")
    i=$((i+1))
  done
  for (( i=0; i<${#before[@]}; i++ )); do
    if [[ "${before[$i]}" == "--test" && $((i+1)) -lt ${#before[@]} ]]; then
      target="${before[$((i+1))]}"
      if (( i+2 < ${#before[@]} )); then
        local candidate="${before[$((i+2))]}"
        if [[ "$candidate" != -* ]]; then
          filter="$candidate"
        fi
      fi
      break
    fi
  done
  if [[ -z "$target" ]]; then
    test_fail INVALID_CASE_SELECTION "${label} lacks a direct target identity"
  fi
  local roster
  if ! roster="$(pinned_direct_cases "$roster_key")"; then
    test_fail INVALID_CASE_SELECTION "${label} lacks a pinned direct case roster"
  fi
  local -a expected_ids=()
  local expected_line
  while IFS= read -r expected_line; do
    [[ -n "$expected_line" ]] || continue
    expected_ids+=("$expected_line")
  done <<< "$roster"
  if [[ "${#expected_ids[@]}" -eq 0 ]]; then
    test_fail INVALID_CASE_SELECTION "${label} pinned direct case roster is empty"
  fi
  local duplicate_expected
  duplicate_expected="$(printf '%s\n' "${expected_ids[@]}" | sort | uniq -d)"
  if [[ -n "$duplicate_expected" ]]; then
    test_fail INVALID_CASE_SELECTION "${label} pinned direct case roster contains duplicates"
  fi

  fixture_phase "case:${label}" || env_fail CAPACITY_UNAVAILABLE "fixture capacity check failed before ${label}"
  local cache_key
  cache_key="$(printf '%s\n' "${before[@]}" | tr '\n' ' ')$filter"
  if [[ -z "${DISCOVERY_DONE[$cache_key]:-}" ]]; then
    local -a discover_cmd=("${before[@]}" "--" "--list" "--ignored")
    local discover_status=0
    run_sanitized_capture "${discover_cmd[@]}" || discover_status=$?
    if [[ "$capture_filter_failed" -ne 0 ]]; then
      unknown_fail OUTPUT_FILTER_FAILED 3 "${label} discovery output filter failed"
    fi
    if [[ "$discover_status" -ne 0 ]]; then
      unknown_fail DISCOVERY_FAILED "$discover_status" "${label} discovery failed with status ${discover_status}"
    fi
    local -A seen=()
    local discovered_count=0 line name
    while IFS= read -r line; do
      [[ -n "$line" ]] || continue
      if [[ "$line" == "output sanitized: additional lines suppressed" ]]; then
        test_fail DISCOVERY_FAILED "${label} discovery output was truncated"
      fi
      if [[ ! "$line" =~ ^[A-Za-z0-9_.:-]+:\ test$ ]]; then
        test_fail DISCOVERY_FAILED "${label} discovery returned malformed output"
      fi
      name="${line%: test}"
      if [[ -n "${seen[$name]:-}" ]]; then
        test_fail DISCOVERY_FAILED "${label} discovery returned duplicate case ${name}"
      fi
      seen["$name"]=1
      discovered_count=$((discovered_count + 1))
    done < "$capture_file"
    if [[ "$discovered_count" -eq 0 ]]; then
      test_fail DISCOVERY_FAILED "${label} discovery returned no ignored cases"
    fi
    if [[ "$discovered_count" -ne "${#expected_ids[@]}" ]]; then
      test_fail MISSING_MANDATORY_CASE "${label} discovery case count does not match its pinned roster"
    fi
    for name in "${expected_ids[@]}"; do
      if [[ "${seen[$name]:-0}" != "1" ]]; then
        test_fail MISSING_MANDATORY_CASE "${label} discovery is missing pinned case ${name}"
      fi
    done
    DISCOVERY_DONE["$cache_key"]=1
  fi

  local status=0
  run_sanitized_capture "${exec_cmd[@]}" || status=$?
  if [[ -n "$capture_output" ]]; then
    printf '%s\n' "$capture_output"
  fi
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${label} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    record_case "$label" FAIL "EXIT_${status}" "tests/rustfs/run-ci-supervised.sh" "direct target failed"
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${label} failed with status ${status}"
  fi
  validate_direct_proof "$label" "$roster"
  local name case_id
  for name in "${expected_ids[@]}"; do
    case_id="${label}::${name}"
    if [[ ! "$case_id" =~ ^[A-Za-z0-9_.:-]{1,256}$ ]]; then
      record_case "fixture_case_identity" FAIL "INVALID_CASE_IDENTITY" \
        "tests/rustfs/run-ci-supervised.sh" "direct invocation case identity exceeds its bound"
      test_fail INVALID_CASE_SELECTION "${label} direct case identity exceeds its bound"
    fi
    record_case "$case_id" PASS "" "tests/rustfs/run-ci-supervised.sh" "$label"
  done
}

run_delegated_case() {
  local label="$1"
  local mode="$2"
  shift 2
  local -a child_cmd=("$@")
  fixture_phase "case:${label}" || env_fail CAPACITY_UNAVAILABLE "fixture capacity check failed before ${label}"
  local child_aux
  if ! child_aux="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-ci-${label}.XXXXXX")"; then
    env_fail TEMP_UNAVAILABLE "could not create private delegated artifact directory"
  fi
  chmod 700 "$child_aux"
  local status=0
  if [[ "$mode" == "d04" ]]; then
    run_sanitized "${child_cmd[@]}" "$child_aux" || status=$?
  else
    run_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR \
      QUERVANT_FIXTURE_STAGE_DIR="$child_aux" "${child_cmd[@]}" || status=$?
  fi
  local child_result=""
  local child_outcome="" child_exit="" child_reason=""
  local child_result_valid=0 child_cases_valid=0 child_cases_present=0 child_cases_text=""
  if [[ -f "$child_aux/result.json" ]]; then
    if child_result="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" read-result --dir "$child_aux" 2>/dev/null)"; then
      child_result_valid=1
      IFS=$'\t' read -r child_outcome child_exit child_reason <<< "$child_result"
    fi
  fi
  if [[ -e "$child_aux/cases.json" || -L "$child_aux/cases.json" ]]; then
    child_cases_present=1
    if child_cases_text="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" emit-cases --dir "$child_aux")"; then
      child_cases_valid=1
    fi
  fi
  if [[ "$child_cases_valid" -eq 1 ]]; then
    append_case_log_text "$child_cases_text" || true
  fi
  if [[ "$status" -ne 0 ]]; then
    if [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
      record_case "delegated_${label}" FAIL "EXIT_${status}" "tests/rustfs/run-ci-supervised.sh" "delegated child exited abnormally"
      rm -rf -- "$child_aux" || temp_cleanup_failed=1
      unknown_fail ABNORMAL_CHILD_EXIT 3 "${label} child exited abnormally"
    fi
    if [[ "$child_result_valid" -ne 1 || "$child_exit" != "$status" || -z "$child_outcome" || -z "$child_reason" ]]; then
      record_case "delegated_${label}" FAIL "CHILD_RESULT_MISMATCH" "tests/rustfs/run-ci-supervised.sh" "delegated child result missing or mismatched"
      rm -rf -- "$child_aux" || temp_cleanup_failed=1
      unknown_fail CHILD_RESULT_MISMATCH "$status" "${label} child result missing or mismatched"
    fi
    if [[ "$child_cases_present" -eq 1 && "$child_cases_valid" -ne 1 ]]; then
      record_case "delegated_${label}" FAIL "CHILD_CASES_INVALID" "tests/rustfs/run-ci-supervised.sh" "delegated child case evidence invalid"
      rm -rf -- "$child_aux" || temp_cleanup_failed=1
      unknown_fail CHILD_CASES_INVALID "$status" "${label} child case evidence invalid"
    fi
    if [[ "$child_cases_present" -eq 0 && "$child_outcome" == "TEST_FAILURE" ]]; then
      record_case "delegated_${label}" FAIL "CHILD_CASES_INVALID" "tests/rustfs/run-ci-supervised.sh" "delegated child lacks TEST_FAILURE case evidence"
      rm -rf -- "$child_aux" || temp_cleanup_failed=1
      unknown_fail CHILD_CASES_INVALID "$status" "${label} child lacks case evidence"
    fi
    record_case "delegated_${label}" FAIL "CHILD_EXIT_${status}" "tests/rustfs/run-ci-supervised.sh" "$label delegated runner failed"
    printf 'run-ci-supervised: %s delegated child failed with status %s (outcome=%s reason=%s)\n' \
      "$label" "$status" "$child_outcome" "$child_reason" >&2
    if [[ "$child_cases_valid" -eq 1 ]]; then
      python3 "${REPO_ROOT}/tests/qa/run_artifact.py" failure-summary --dir "$child_aux" >&2 || true
    fi
    rm -rf -- "$child_aux" || temp_cleanup_failed=1
    if [[ -e "$child_aux" || -L "$child_aux" ]]; then temp_cleanup_failed=1; fi
    case "$child_outcome" in
      TEST_FAILURE) result_outcome="TEST_FAILURE"; result_reason="CHILD_TEST_FAILURE" ;;
      ENVIRONMENT_FAILURE) result_outcome="ENVIRONMENT_FAILURE"; result_reason="CHILD_ENVIRONMENT_FAILURE" ;;
      *) result_outcome="UNKNOWN"; result_reason="CHILD_UNKNOWN_FAILURE" ;;
    esac
    result_exit="$status"
    exit "$status"
  fi
  if [[ "$child_result_valid" -ne 1 || "$child_outcome" != "PASS" || "$child_exit" != "0" || "$child_cases_valid" -ne 1 ]]; then
    record_case "delegated_${label}" FAIL "CHILD_RESULT_INVALID" "tests/rustfs/run-ci-supervised.sh" "delegated child result or case roster invalid"
    rm -rf -- "$child_aux" || temp_cleanup_failed=1
    test_fail CHILD_RESULT_INVALID "${label} delegated child result or case roster invalid"
  fi
  record_case "delegated_${label}" PASS "" "tests/rustfs/run-ci-supervised.sh" "delegated runner passed"
  rm -rf -- "$child_aux" || temp_cleanup_failed=1
  if [[ -e "$child_aux" || -L "$child_aux" ]]; then temp_cleanup_failed=1; fi
}

stage_dir="${QUERVANT_FIXTURE_STAGE_DIR:-}"
early_supervised=0
if [[ -n "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
  early_supervised=1
fi
if [[ -n "${CODEGRINDER_CHECK_ARTIFACT_DIR+x}" ]]; then
  artifact_dir="${CODEGRINDER_CHECK_ARTIFACT_DIR}"
  if [[ -z "$artifact_dir" ]]; then
    printf 'run-ci-supervised: CODEGRINDER_CHECK_ARTIFACT_DIR is set but empty\n' >&2
    exit 2
  fi
  if ! python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-dir "$artifact_dir"; then
    printf 'run-ci-supervised: CODEGRINDER_CHECK_ARTIFACT_DIR is not an owned private directory\n' >&2
    exit 2
  fi
elif [[ "$early_supervised" == "1" && -n "$stage_dir" ]]; then
  artifact_dir="$stage_dir"
  if ! python3 "${REPO_ROOT}/tests/qa/run_artifact.py" validate-dir "$artifact_dir"; then
    printf 'run-ci-supervised: staged artifact directory is not private\n' >&2
    exit 2
  fi
fi
trap finish_exit EXIT
trap 'result_outcome="UNKNOWN"; result_reason="INTERRUPTED"; result_exit=3; exit 3' TERM INT
if [[ -z "$artifact_dir" ]]; then
  standalone_status=0
  standalone_artifact_dir="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-ci-artifact.XXXXXX" 2>/dev/null)" || standalone_status=$?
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
if [[ "$#" -ne 0 ]]; then
  usage_fail
fi
setup_status=0
case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-ci-cases.XXXXXX" 2>/dev/null)" || setup_status=$?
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
capture_file="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-ci-capture.XXXXXX" 2>/dev/null)" || setup_status=$?
if [[ "$setup_status" -ne 0 || -z "$capture_file" ]]; then
  capture_file=""
  setup_allocation_failed "CAPTURE_SETUP_FAILED" "could not create private capture file" "$setup_status"
fi
if ! chmod 600 "$capture_file"; then
  setup_identity_failed "CAPTURE_SETUP_FAILED" "ENVIRONMENT_FAILURE" "SETUP_PERMISSIONS_FAILED" 2 "could not secure private capture file"
fi
if ! capture_file_identity="$(python3 "${REPO_ROOT}/tests/qa/run_artifact.py" record-identity --path "$capture_file" 2>/dev/null)"; then
  capture_file_identity=""
  setup_identity_failed "CAPTURE_IDENTITY_FAILED" "UNKNOWN" "SETUP_IDENTITY_FAILED" 3 "could not record private capture identity"
fi
setup_failure_code="WORK_SETUP_FAILED"
work="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-ci-work.XXXXXX")"
setup_failure_code=""
if ! chmod 700 "$work"; then
  setup_failure_code="WORK_SETUP_FAILED"
  setup_cleanup_failed=1
  printf 'run-ci-supervised: could not secure private work directory\n' >&2
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="SETUP_PERMISSIONS_FAILED"
  result_exit=2
  exit 2
fi

printf '== prebuild exact supervised target configurations ==\n'
fixture_phase "pre-prebuild" || env_fail CAPACITY_UNAVAILABLE "fixture capacity check failed before prebuild"
if ! run_sanitized cargo fetch --locked >/dev/null; then
  env_fail CARGO_FETCH_FAILED "cargo fetch failed"
fi
PROTOC="$(python3 tests/etcd/protoc-path.py)"
export PROTOC
protoc_version_status=0
protoc_version="$(fixture_guarded_command "$PROTOC" --version 2>/dev/null)" || protoc_version_status=$?
if [[ "$protoc_version_status" -eq 122 ]]; then
  env_fail ADMISSION_CLOSED "fixture admission closed before protoc version"
fi
[ "$protoc_version" = "libprotoc 31.1" ] || {
  env_fail PROTOC_VERSION "unexpected protoc version"
}
for prebuild in \
  "test --locked -p quervant-objectstore --features s3 --tests --no-run" \
  "test --locked -p quervant-core --all-features --tests --no-run" \
  "test --locked -p quervant-distributed --all-features --all-targets --no-run"; do
  # shellcheck disable=SC2086
  if ! run_sanitized cargo $prebuild >/dev/null; then
    env_fail PREBUILD_FAILED "prebuild failed: ${prebuild}"
  fi
done
fixture_phase "post-prebuild" || env_fail CAPACITY_UNAVAILABLE "fixture capacity check failed after prebuild"

if [[ "${fixture_supervised:-0}" == "1" ]]; then
  fixture_env_file="${QUERVANT_FIXTURE_SESSION_DIR}/fixture.env"
  if ! python3 "${SUPERVISOR}" start --capability "${QUERVANT_FIXTURE_CAPABILITY}" \
    --env-out "${fixture_env_file}" --with-provider; then
    env_fail RUSTFS_FIXTURE_STARTUP_FAILED "owned RustFS fixture startup failed"
  fi
  # shellcheck disable=SC1090
  set -a
  . "${fixture_env_file}"
  set +a
  fixture_owner_token="${QUERVANT_FIXTURE_RESOURCE_OWNER:-}"
  export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="${REPO_ROOT}/tests/fixture/cargo-worker-runner.py"
fi

run_direct_case pr13_s3_rustfs s3_rustfs \
  cargo test --locked -p quervant-objectstore --features s3 \
  --test pr13_s3_rustfs -- --ignored --test-threads=1
run_direct_case pr13_proxy_rustfs proxy_rustfs \
  cargo test --locked -p quervant-objectstore --features s3 \
  --test pr13_proxy_rustfs -- --ignored --test-threads=1
run_delegated_case d04_conditional d04 bash tests/rustfs/run-d04.sh --artifact-dir
run_delegated_case publication_authority env bash tests/distributed/run-publication.sh
run_direct_case pr13_remote remote \
  cargo test --locked -p quervant-core --all-features \
  --test pr13_remote -- --ignored --test-threads=1
run_direct_case pr13_oracle oracle \
  cargo test --locked -p quervant-core --all-features \
  --test pr13_oracle -- --ignored --test-threads=1
run_direct_case pr13_oracle_geo oracle_geo \
  cargo test --locked -p quervant-core --all-features \
  --test pr13_oracle_geo -- --ignored --test-threads=1
run_direct_case pr15g_a_rustfs g_a \
  cargo test --locked -p quervant-core --all-features \
  --test pr15g_a_rustfs -- --ignored --test-threads=1
run_direct_case pr15g_b_rustfs g_b \
  cargo test --locked -p quervant-core --all-features \
  --test pr15g_b_rustfs -- --ignored --test-threads=1
run_direct_case pr15g_c_rustfs g_c \
  cargo test --locked -p quervant-core --all-features \
  --test pr15g_c_rustfs -- --ignored --test-threads=1
run_direct_case pr15g_d_rustfs g_d \
  cargo test --locked -p quervant-core --all-features \
  --test pr15g_d_rustfs -- --ignored --test-threads=1
run_direct_case perf06_b1_rustfs perf_b1 \
  cargo test --locked -p quervant-core --all-features \
  --test perf06_b1_rustfs -- --ignored --test-threads=1
run_direct_case m1_batches m1 \
  cargo test --locked -p quervant-core --all-features \
  --test m1_batches -- --ignored --test-threads=1
run_direct_case pr15i_a_rustfs i_a \
  cargo test --locked -p quervant-core --all-features \
  --test pr15i_a_rustfs -- --ignored --test-threads=1
run_direct_case pr15i_b_rustfs i_b \
  cargo test --locked -p quervant-core --all-features \
  --test pr15i_b_rustfs -- --ignored --test-threads=1
run_direct_case m2_patches m2 \
  cargo test --locked -p quervant-core --all-features \
  --test m2_patches -- --ignored --test-threads=1
for i in $(seq 1 3); do
  run_direct_case "m3_delete_by_query_${i}" m3 \
    cargo test --locked -p quervant-core --all-features \
    --test m3_delete_by_query -- --ignored --test-threads=1
done
for i in $(seq 1 3); do
  run_direct_case "m5_mutation_qualification_${i}" m5 \
    cargo test --locked -p quervant-core --all-features \
    --test m5_mutation_qualification -- --ignored --test-threads=1
done
run_direct_case pr13_remote_proxy remote_proxy \
  cargo test --locked -p quervant-core --all-features \
  --test pr13_remote_proxy -- --ignored --test-threads=1
run_direct_case pr13_crash_k0 crash_k0 \
  cargo test --locked -p quervant-core --all-features \
  --test pr13_crash_rustfs k0 -- --ignored --test-threads=1
for i in $(seq 1 10); do
  run_direct_case "pr13_crash_k05_${i}" crash_k05 \
    cargo test --locked -p quervant-core --all-features \
    --test pr13_crash_rustfs k05 -- --ignored --test-threads=1
done

printf 'supervised RustFS fixture acceptance passed\n'
pass_exit "PASSED"
