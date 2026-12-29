#!/usr/bin/env bash
# Run the real etcd suites in isolated, pinned infrastructure.
#
# The no-argument form is the mandatory full runner. Optional focused modes use
# the same owned etcd/protoc setup. Completed invocations write a sanitized
# private result.json + per-case cases.json through tests/qa/run_artifact.py.
set -euo pipefail
script_dir_early="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root_early="$(cd "${script_dir_early}/../.." && pwd)"
if [[ "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" && -z "${QUERVANT_FIXTURE_ACTIVE:-}" ]]; then
  exec python3 "${repo_root_early}/tests/fixture/supervisor.py" exec --profile etcd -- \
    bash "${BASH_SOURCE[0]}" "$@"
fi
fixture_supervised=0

result_outcome="UNSET"
result_reason="UNSET"
result_exit=0
case_log=""
recovered_case_log=""
capture_file=""
capture_output=""
capture_child_status=0
capture_filter_failed=0
discovered_listing=""
artifact_dir=""
standalone_artifact_dir=""
standalone_artifact_identity=""
case_log_identity=""
recovered_case_log_identity=""
capture_file_identity=""
work=""
repo_root=""
case_log_overflow=0
setup_failure_code=""
setup_cleanup_failed=0
fixture_env_file=""
fixture_owner_token=""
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
    printf 'run.sh: private case evidence exceeds its byte bound\n' >&2
    return 0
  fi
  printf '%s\n' "$line" >> "$case_log"
}
fail() {
  printf 'run.sh: %s\n' "$*" >&2
  if [[ "$result_outcome" == "UNSET" ]]; then
    result_outcome="UNKNOWN"
    result_reason="${RESULT_REASON:-UNCLASSIFIED_FAILURE}"
    result_exit=1
  fi
  exit "${result_exit:-1}"
}
unknown_fail() {
  local reason="$1" code="$2"
  shift 2
  printf 'run.sh: %s\n' "$*" >&2
  if [[ "$code" -lt 1 || "$code" -gt 123 ]]; then
    reason="ABNORMAL_CHILD_EXIT"
    code=3
  fi
  result_outcome="UNKNOWN"
  result_reason="$reason"
  result_exit="$code"
  exit "$code"
}
test_fail() {
  local reason="$1"
  shift
  printf 'run.sh: %s\n' "$*" >&2
  result_outcome="TEST_FAILURE"
  result_reason="$reason"
  result_exit=1
  exit 1
}
env_fail() {
  local reason="$1"
  shift
  printf 'run.sh: %s\n' "$*" >&2
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="$reason"
  result_exit=2
  exit 2
}
usage_fail() {
  printf 'usage: run.sh [--enrollment-smoke|--active-smoke]\n' >&2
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
  printf 'run.sh: %s\n' "$message" >&2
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
  printf 'run.sh: %s\n' "$message" >&2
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
  python3 "${repo_root}/tests/fixture/supervisor.py" phase \
    --capability "${QUERVANT_FIXTURE_CAPABILITY}" --label "$label"
}
remove_owned_temp_file() {
  local path="$1" identity="$2"
  [[ -n "$path" && -n "$identity" ]] || return 0
  python3 "${repo_root}/tests/qa/run_artifact.py" remove-owned \
    --path "$path" --identity "$identity"
}
remove_owned_temp_dir() {
  local path="$1" identity="$2"
  [[ -n "$path" && -n "$identity" ]] || return 0
  python3 "${repo_root}/tests/qa/run_artifact.py" remove-owned-directory \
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
fixture_cleanup() {
  local cleanup_status=0
  if [[ "${fixture_supervised}" == "1" ]]; then
    if [[ -n "${fixture_owner_token:-}" ]]; then
      if ! python3 "${repo_root}/tests/fixture/supervisor.py" stop \
        --capability "${QUERVANT_FIXTURE_CAPABILITY}" --owner-token "$fixture_owner_token"; then
        cleanup_status=1
      fi
    fi
    if [[ -n "${fixture_env_file:-}" ]]; then
      rm -f "${fixture_env_file}" || cleanup_status=1
      [[ ! -e "${fixture_env_file}" && ! -L "${fixture_env_file}" ]] || cleanup_status=1
    fi
    if ! python3 "${repo_root}/tests/fixture/supervisor.py" verify-cleanup \
      --capability "${QUERVANT_FIXTURE_CAPABILITY}"; then
      cleanup_status=1
    fi
  fi
  if [[ -n "$work" ]]; then
    rm -rf -- "$work" || cleanup_status=1
  fi
  return "$cleanup_status"
}
finish_exit() {
  local status=$?
  trap - EXIT
  set +e
  local cleanup_status=0
  fixture_cleanup || cleanup_status=$?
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
      record_case "fixture_cleanup" FAIL "CLEANUP_FAILED" "tests/etcd/run.sh" "owned fixture cleanup or removal verification failed"
      cleanup_row_recorded=1
    fi
    printf 'run.sh: owned fixture cleanup or removal verification failed\n' >&2
    if [[ "$outcome" == "PASS" ]]; then
      outcome="ENVIRONMENT_FAILURE"
      reason="CLEANUP_FAILED"
      exit_code=2
    fi
  fi
  if [[ -z "$artifact_dir" ]]; then
    if [[ "$cleanup_status" -ne 0 ]]; then
      printf 'run.sh: owned setup cleanup uncertain; residual may remain\n' >&2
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
        if python3 "${repo_root}/tests/qa/run_artifact.py" validate-cases --file "$case_log" --require-pass >/dev/null 2>&1; then
          case_log_valid=1
        fi
      elif python3 "${repo_root}/tests/qa/run_artifact.py" validate-cases --file "$case_log" >/dev/null 2>&1; then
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
    printf '%s\n' "run.sh: owned case evidence is missing or invalid" >&2
    local recovery_code=""
    local recovery_status=0
    if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
      if recovered_case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-etcd-recovered.XXXXXX")"; then
        if ! chmod 600 "$recovered_case_log" \
          || ! recovered_case_log_identity="$(python3 "${repo_root}/tests/qa/run_artifact.py" record-identity --path "$recovered_case_log")"; then
          recovered_case_log_identity=""
          cleanup_status=1
          setup_cleanup_failed=1
          printf 'run.sh: could not record recovered case evidence identity\n' >&2
        fi
      else
        recovered_case_log=""
      fi
    fi
    if [[ -n "$case_log" && -n "$case_log_identity" && -n "$recovered_case_log" && -n "$recovered_case_log_identity" ]]; then
      local -a recovery_args=(recover-cases --file "$case_log" --output "$recovered_case_log" --source tests/etcd/run.sh)
      if [[ "$case_log_overflow" -ne 0 ]]; then
        recovery_args+=(--overflow)
      fi
      recovery_code="$(python3 "${repo_root}/tests/qa/run_artifact.py" "${recovery_args[@]}")" || recovery_status=$?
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
      printf 'run.sh: owned case evidence recovery failed; retaining established result\n' >&2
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
    --source tests/etcd/run.sh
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
  python3 "${repo_root}/tests/qa/run_artifact.py" "${finalize_args[@]}" || finalize_status=$?
  exit "$finalize_status"
}
fixture_guarded_command() {
  if [[ "${fixture_supervised:-0}" == "1" ]]; then
    python3 "${repo_root}/tests/fixture/supervisor.py" guarded \
      --capability "${QUERVANT_FIXTURE_CAPABILITY}" -- "$@"
  else
    "$@"
  fi
}
run_sanitized() {
  local -a pipeline_status
  local child_status filter_status
  set +e
  fixture_guarded_command "$@" 2>&1 | python3 "${repo_root}/tests/qa/run_artifact.py" filter-output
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
  fixture_guarded_command "$@" 2>&1 | python3 "${repo_root}/tests/qa/run_artifact.py" filter-output \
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
    printf 'run.sh: sanitized output filter failed (status %s)\n' "$filter_status" >&2
    return 1
  fi
  capture_filter_failed=0
  if [[ "$capture_child_status" -eq 122 ]]; then
    RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before command launch"
  fi
  return "$capture_child_status"
}

# Select exactly one discovered full test name for a smoke leaf. The complete
# discovered name is retained; no module path is reconstructed.
select_d05_case() {
  local names="$1" leaf="$2" label="$3" matches count
  matches="$(printf '%s\n' "$names" | grep -E "(^|::)${leaf}$" || true)"
  count="$(printf '%s\n' "$matches" | sed '/^$/d' | wc -l | tr -d ' ')"
  if [ "$count" -ne 1 ]; then
    printf 'run.sh: %s not uniquely discovered (matches=%s)\n' "$label" "$count" >&2
    return 1
  fi
  printf '%s\n' "$matches"
}

extract_listed_cases() {
  printf '%s\n' "$1" \
    | sed -n 's/^\([A-Za-z0-9_.:-][A-Za-z0-9_.:-]*\): test$/\1/p'
}

extract_failed_cases() {
  local output="$1"
  printf '%s\n' "$output" \
    | sed -n 's/^test \([A-Za-z0-9_.:-]*\) \.\.\. FAILED$/\1/p' \
    | sort -u
}

extract_panic_locations() {
  local output="$1"
  printf '%s\n' "$output" \
    | sed -n 's/^panic-location \(\(crates\|tests\|benchmarks\)\/[A-Za-z0-9_./-]*\.rs\):\([0-9][0-9]*\):\([0-9][0-9]*\)$/\1:\3:\4/p' \
    | grep -v -E '/(\.|\.\.)(/|$)' \
    | sort -u || true
}

classify_failed_target() {
  local label="$1" selected="${2:-}" status="$3" output="$4"
  local failed_names count failed_name locations location_count location path line column remainder
  failed_names="$(extract_failed_cases "$output")"
  count="$(printf '%s\n' "$failed_names" | grep -c . || true)"
  if [[ "$count" != "1" ]]; then
    return 0
  fi
  failed_name="$(printf '%s\n' "$failed_names" | head -n 1)"
  if [[ -n "$selected" && "$failed_name" != "$selected" ]]; then
    record_case "$failed_name" FAIL "EXIT_${status}" "tests/etcd/run.sh" "$label"
    unknown_fail CASE_UNEXPECTED_FAILURE "$status" \
      "${label} reported unexpected failed case ${failed_name} with status ${status}"
  fi
  locations="$(extract_panic_locations "$output")"
  location_count="$(printf '%s\n' "$locations" | grep -c . || true)"
  if [[ "$location_count" != "1" ]]; then
    return 0
  fi
  location="$(printf '%s\n' "$locations" | head -n 1)"
  path="${location%%:*}"
  remainder="${location#*:}"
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
  printf 'run.sh: %s %s failed at %s:%s:%s (status %s)\n' \
    "$label" "$failed_name" "$path" "$line" "$column" "$status" >&2
  test_fail TEST_CASE_FAILED "${label} ${failed_name} failed with status ${status}"
}

# Execute one discovered ignored case exactly once and classify the result.
run_exact_selected() {
  local label="$1" name="$2"
  shift 2
  fixture_phase "case:${name}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${name}"
  }
  local -a cmd=(cargo test --locked -p quervant-distributed "$@" "$name")
  cmd+=(-- --ignored --exact --test-threads=1)
  local output status=0 passed failed ignored
  run_sanitized_capture "${cmd[@]}" || status=$?
  output="$capture_output"
  printf '%s\n' "$output"
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    record_case "$name" ERROR "OUTPUT_FILTER_FAILED" "tests/etcd/run.sh" "$label output filter failed"
    unknown_fail OUTPUT_FILTER_FAILED 3 "${label} ${name} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    if [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
      record_case "$name" FAIL "EXIT_${status}" "tests/etcd/run.sh" "$label"
      unknown_fail ABNORMAL_CHILD_EXIT 3 "${label} ${name} failed with abnormal status ${status}"
    fi
    classify_failed_target "$label" "$name" "$status" "$output"
    record_case "$name" FAIL "EXIT_${status}" "tests/etcd/run.sh" "$label"
    unknown_fail CASE_COMMAND_UNKNOWN "$status" "${label} ${name} failed with status ${status}"
  fi
  passed="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. \([0-9][0-9]*\) passed; \([0-9][0-9]*\) failed;.*/\1/p' \
    | tail -n 1)"
  failed="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. [0-9][0-9]* passed; \([0-9][0-9]*\) failed;.*/\1/p' \
    | tail -n 1)"
  ignored="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. [0-9][0-9]* passed; [0-9][0-9]* failed; \([0-9][0-9]*\) ignored;.*/\1/p' \
    | tail -n 1)"
  local ok_lines total_ok_lines summary_lines failed_ignored_lines suppressed_lines
  ok_lines="$(printf '%s\n' "$output" | grep -Fxc "test ${name} ... ok" || true)"
  total_ok_lines="$(printf '%s\n' "$output" \
    | grep -Ec '^test [A-Za-z0-9_.:-]+ \.\.\. ok$' || true)"
  summary_lines="$(printf '%s\n' "$output" | grep -Ec '^test result: (ok|FAILED)\. ' || true)"
  failed_ignored_lines="$(printf '%s\n' "$output" \
    | grep -Ec '^test [A-Za-z0-9_.:-]+ \.\.\. (FAILED|ignored)$' || true)"
  suppressed_lines="$(printf '%s\n' "$output" \
    | grep -Fxc "output sanitized: additional lines suppressed" || true)"
  if [[ "$passed" != "1" || "$failed" != "0" || "${ignored:-1}" != "0" \
    || "$ok_lines" != "1" || "$total_ok_lines" != "1" || "$summary_lines" != "1" \
    || "$failed_ignored_lines" != "0" || "$suppressed_lines" != "0" ]]; then
    record_case "$name" FAIL "UNEXPECTED_CASE_COUNT" "tests/etcd/run.sh" "$label"
    printf 'run.sh: %s executed %s passed / %s failed (%s ignored, identity=%s summary=%s); expected exactly 1 passed and 0 failed\n' \
      "$label" "${passed:-0}" "${failed:-0}" "${ignored:-0}" "$ok_lines" "$summary_lines" >&2
    test_fail UNEXPECTED_CASE_COUNT \
      "${label} ${name} executed ${passed:-0} passed / ${failed:-0} failed; expected exactly 1 passed and 0 failed"
  fi
  record_case "$name" PASS "" "tests/etcd/run.sh" "$label"
}

# Execute one exact case through the legacy wrapper used by smoke/full callers.
run_d05_exact() {
  local label="$1" spool="$2"
  shift 2
  : "$spool"
  local name="${!#}"
  local -a selector=("${@:1:$#-1}")
  run_exact_selected "$label" "$name" "${selector[@]}"
}

discover_ignored() {
  local label="$1"
  shift
  local -a cmd=(cargo test --locked -p quervant-distributed "$@" -- --list --ignored)
  local status=0
  : "$label"
  run_sanitized_capture "${cmd[@]}" || status=$?
  discovered_listing="$capture_output"
  return "$status"
}

require_discovery_status() {
  local message="$1" status="$2"
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    unknown_fail OUTPUT_FILTER_FAILED 3 "${message} (output filter failed)"
  fi
  if [[ "$status" -ne 0 ]]; then
    if [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
      unknown_fail ABNORMAL_CHILD_EXIT 3 "${message} with abnormal status ${status}"
    fi
    unknown_fail DISCOVERY_FAILED "$status" "${message} with status ${status}"
  fi
}

run_discovery_required() {
  local label="$1" message="$2"
  shift 2
  local status=0
  discover_ignored "$label" "$@" || status=$?
  require_discovery_status "$message" "$status"
}

check_nonempty_unique_cases() {
  local label="$1" cases="$2" failure_reason="$3"
  local duplicates
  if [[ -z "$cases" ]]; then
    test_fail "$failure_reason" "${label} has no ignored cases"
  fi
  duplicates="$(printf '%s\n' "$cases" | sort | uniq -d)"
  if [[ -n "$duplicates" ]]; then
    test_fail "$failure_reason" "${label} has duplicate discovered cases: ${duplicates}"
  fi
}

run_broad_target() {
  local label="$1" expected="$2"
  shift 2
  fixture_phase "target:${label}" || {
    RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before ${label}"
  }
  local -a cmd=(cargo test --locked -p quervant-distributed "$@")
  local output status=0
  run_sanitized_capture "${cmd[@]}" || status=$?
  output="$capture_output"
  printf '%s\n' "$output"
  local expected_count ok_count failed_count ignored_count summary_passed summary_failed summary_ignored
  expected_count="$(printf '%s\n' "$expected" | sed '/^$/d' | wc -l | tr -d ' ')"
  if [[ "$capture_filter_failed" -ne 0 ]]; then
    record_case "${label}_target" ERROR "OUTPUT_FILTER_FAILED" "tests/etcd/run.sh" "$label output filter failed"
    unknown_fail OUTPUT_FILTER_FAILED 3 "${label} output filter failed"
  fi
  if [[ "$status" -ne 0 ]]; then
    local failed_names failed_name
    failed_names="$(extract_failed_cases "$output")"
    if [[ -n "$failed_names" ]]; then
      while IFS= read -r failed_name; do
        [[ -n "$failed_name" ]] || continue
        record_case "$failed_name" FAIL "EXIT_${status}" "tests/etcd/run.sh" "$label"
      done <<< "$failed_names"
    else
      record_case "${label}_target" FAIL "EXIT_${status}" "tests/etcd/run.sh" "$label"
    fi
    if [[ "$status" -lt 1 || "$status" -gt 123 ]]; then
      unknown_fail ABNORMAL_CHILD_EXIT 3 "${label} failed with abnormal status ${status}"
    fi
    unknown_fail TARGET_COMMAND_UNKNOWN "$status" "${label} failed with status ${status}"
  fi
  ok_count="$(printf '%s\n' "$output" | sed -n 's/^test [A-Za-z0-9_.:-]* \.\.\. ok$//p' | wc -l | tr -d ' ')"
  failed_count="$(printf '%s\n' "$output" | sed -n 's/^test [A-Za-z0-9_.:-]* \.\.\. FAILED$/x/p' | wc -l | tr -d ' ')"
  ignored_count="$(printf '%s\n' "$output" | sed -n 's/^test [A-Za-z0-9_.:-]* \.\.\. ignored$/x/p' | wc -l | tr -d ' ')"
  summary_passed="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. \([0-9][0-9]*\) passed; \([0-9][0-9]*\) failed;.*/\1/p' | tail -n 1)"
  summary_failed="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. [0-9][0-9]* passed; \([0-9][0-9]*\) failed;.*/\1/p' | tail -n 1)"
  summary_ignored="$(printf '%s\n' "$output" \
    | sed -n 's/^test result: ok\. [0-9][0-9]* passed; [0-9][0-9]* failed; \([0-9][0-9]*\) ignored;.*/\1/p' | tail -n 1)"
  local summary_lines suppressed_lines
  summary_lines="$(printf '%s\n' "$output" | grep -Ec '^test result: (ok|FAILED)\. ' || true)"
  suppressed_lines="$(printf '%s\n' "$output" \
    | grep -Fxc "output sanitized: additional lines suppressed" || true)"
  local missing=0 duplicate=0
  while IFS= read -r name; do
    [[ -n "$name" ]] || continue
    local count
    count="$(printf '%s\n' "$output" | grep -Fxc "test ${name} ... ok" || true)"
    if [[ "$count" -eq 0 ]]; then
      record_case "$name" NOT_RUN "UNEXPECTED_CASE_COUNT" "tests/etcd/run.sh" "$label"
      missing=$((missing + 1))
    elif [[ "$count" -ne 1 ]]; then
      record_case "$name" FAIL "UNEXPECTED_CASE_COUNT" "tests/etcd/run.sh" "$label"
      duplicate=$((duplicate + 1))
    fi
  done <<< "$expected"
  if [[ "$missing" -ne 0 || "$duplicate" -ne 0 || "$failed_count" -ne 0 || "$ignored_count" -ne 0 \
    || "$ok_count" -ne "$expected_count" || "${summary_passed:-0}" != "$expected_count" \
    || "${summary_failed:-1}" != "0" || "${summary_ignored:-1}" != "0" \
    || "$summary_lines" -ne 1 || "$suppressed_lines" -ne 0 ]]; then
    printf 'run.sh: %s executed %s passed / %s failed / %s ignored; expected %s passed and 0 failed\n' \
      "$label" "${ok_count:-0}" "${failed_count:-0}" "${ignored_count:-0}" "$expected_count" >&2
    test_fail UNEXPECTED_CASE_COUNT \
      "${label} executed ${ok_count:-0} passed / ${failed_count:-0} failed; expected ${expected_count} passed and 0 failed"
  fi
  while IFS= read -r name; do
    [[ -n "$name" ]] || continue
    record_case "$name" PASS "" "tests/etcd/run.sh" "$label"
  done <<< "$expected"
}

main() {
  repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
  cd "$repo_root"

  local stage_dir="${QUERVANT_FIXTURE_STAGE_DIR:-}"
  local early_supervised=0
  if [[ -n "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
    early_supervised=1
  fi
  if [[ -n "${CODEGRINDER_CHECK_ARTIFACT_DIR+x}" ]]; then
    artifact_dir="${CODEGRINDER_CHECK_ARTIFACT_DIR}"
    if [[ -z "$artifact_dir" ]]; then
      printf 'run.sh: CODEGRINDER_CHECK_ARTIFACT_DIR is set but empty\n' >&2
      exit 2
    fi
    if ! python3 tests/qa/run_artifact.py validate-dir "$artifact_dir"; then
      printf 'run.sh: CODEGRINDER_CHECK_ARTIFACT_DIR is not an owned private directory\n' >&2
      exit 2
    fi
  elif [[ "$early_supervised" == "1" && -n "$stage_dir" ]]; then
    artifact_dir="$stage_dir"
    if ! python3 tests/qa/run_artifact.py validate-dir "$artifact_dir"; then
      printf 'run.sh: staged artifact directory is not private\n' >&2
      exit 2
    fi
  fi
  trap finish_exit EXIT
  trap 'result_outcome="UNKNOWN"; result_reason="INTERRUPTED"; result_exit=3; exit 3' TERM INT
  if [[ -z "$artifact_dir" ]]; then
    local standalone_status=0
    standalone_artifact_dir="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-etcd-artifact.XXXXXX" 2>/dev/null)" || standalone_status=$?
    if [[ "$standalone_status" -ne 0 || -z "$standalone_artifact_dir" ]]; then
      standalone_artifact_dir=""
      setup_allocation_failed "STANDALONE_SETUP_FAILED" "could not create private standalone artifact directory" "$standalone_status"
    fi
    if ! chmod 700 "$standalone_artifact_dir"; then
      setup_identity_failed "STANDALONE_SETUP_FAILED" "ENVIRONMENT_FAILURE" "SETUP_PERMISSIONS_FAILED" 2 "could not secure private standalone artifact directory"
    fi
    if ! standalone_artifact_identity="$(python3 tests/qa/run_artifact.py record-identity --directory --path "$standalone_artifact_dir" 2>/dev/null)"; then
      standalone_artifact_identity=""
      setup_identity_failed "STANDALONE_SETUP_FAILED" "UNKNOWN" "SETUP_IDENTITY_FAILED" 3 "could not record private standalone artifact directory identity"
    fi
    artifact_dir="$standalone_artifact_dir"
  fi

  local setup_status=0
  case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-etcd-cases.XXXXXX" 2>/dev/null)" || setup_status=$?
  if [[ "$setup_status" -ne 0 || -z "$case_log" ]]; then
    case_log=""
    setup_allocation_failed "CASE_LOG_SETUP_FAILED" "could not create private case evidence file" "$setup_status"
  fi
  if ! chmod 600 "$case_log"; then
    setup_identity_failed "CASE_LOG_SETUP_FAILED" "ENVIRONMENT_FAILURE" "SETUP_PERMISSIONS_FAILED" 2 "could not secure private case evidence file"
  fi
  if ! case_log_identity="$(python3 tests/qa/run_artifact.py record-identity --path "$case_log" 2>/dev/null)"; then
    case_log_identity=""
    setup_identity_failed "CASE_LOG_IDENTITY_FAILED" "UNKNOWN" "SETUP_IDENTITY_FAILED" 3 "could not record private case evidence identity"
  fi
  setup_status=0
  capture_file="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-etcd-capture.XXXXXX" 2>/dev/null)" || setup_status=$?
  if [[ "$setup_status" -ne 0 || -z "$capture_file" ]]; then
    capture_file=""
    setup_allocation_failed "CAPTURE_SETUP_FAILED" "could not create private sanitized capture file" "$setup_status"
  fi
  if ! chmod 600 "$capture_file"; then
    setup_identity_failed "CAPTURE_SETUP_FAILED" "ENVIRONMENT_FAILURE" "SETUP_PERMISSIONS_FAILED" 2 "could not secure private sanitized capture file"
  fi
  if ! capture_file_identity="$(python3 tests/qa/run_artifact.py record-identity --path "$capture_file" 2>/dev/null)"; then
    capture_file_identity=""
    setup_identity_failed "CAPTURE_IDENTITY_FAILED" "UNKNOWN" "SETUP_IDENTITY_FAILED" 3 "could not record private sanitized capture identity"
  fi

  local mode="full"
  if [ "$#" -gt 1 ]; then
    usage_fail
  fi
  if [ "$#" -eq 1 ]; then
    case "$1" in
      --enrollment-smoke) mode="enrollment-smoke" ;;
      --active-smoke) mode="active-smoke" ;;
      *) usage_fail ;;
    esac
  fi

  # Exact pinned compiler/toolchain.
  case "$(rustc --version)" in
    "rustc 1.98.1 "*) ;;
    *) env_fail TOOLCHAIN_MISMATCH "rustc must be 1.98.1" ;;
  esac
  case "$(cargo --version)" in
    "cargo 1.98.1 "*) ;;
    *) env_fail TOOLCHAIN_MISMATCH "cargo must be 1.98.1" ;;
  esac

  if [[ -n "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
    fixture_supervised=1
  fi
  fixture_phase "pre-etcd-install" || env_fail CAPACITY_UNAVAILABLE "fixture capacity check failed before etcd installation"
  local tmp_root
  tmp_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
  setup_failure_code="WORK_SETUP_FAILED"
  work="$(mktemp -d "$tmp_root/quervant-etcd.XXXXXX")"
  setup_failure_code=""

  local etcd_fixture_dir
  if [[ "$fixture_supervised" == "1" ]]; then
    etcd_fixture_dir="${QUERVANT_FIXTURE_WORK_ROOT}/etcd-fixture"
    mkdir -p "$etcd_fixture_dir"
  else
    etcd_fixture_dir="$work/fixture"
    mkdir "$etcd_fixture_dir"
  fi
  echo "== install pinned etcd fixture =="
  local install_out etcd_bin etcdctl_bin
  install_status=0
  install_out="$(fixture_guarded_command bash tests/etcd/install-fixture.sh "$etcd_fixture_dir" 2>&1)" || install_status=$?
  if [[ "$install_status" -eq 122 ]]; then
    env_fail ADMISSION_CLOSED "fixture admission closed before etcd installation"
  fi
  if [[ "$install_status" -ne 0 ]]; then
    env_fail ETCD_INSTALL_FAILED "pinned etcd fixture installation failed"
  fi
  printf '%s\n' "$install_out"
  etcd_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcd_bin=//p')"
  etcdctl_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcdctl_bin=//p')"
  [ -n "$etcd_bin" ] || env_fail ETCD_INSTALL_FAILED "missing etcd_bin"
  [ -n "$etcdctl_bin" ] || env_fail ETCD_INSTALL_FAILED "missing etcdctl_bin"

  echo "== resolve pinned vendored protoc =="
  local fetch_status=0
  run_sanitized cargo fetch --locked >/dev/null || fetch_status=$?
  if [[ "$fetch_status" -ne 0 ]]; then
    if [[ "$fetch_status" -lt 1 || "$fetch_status" -gt 123 ]]; then
      unknown_fail ABNORMAL_CHILD_EXIT 3 "cargo fetch --locked failed with abnormal status ${fetch_status}"
    fi
    env_fail CARGO_FETCH_FAILED "cargo fetch --locked failed"
  fi
  local expected_protoc
  if ! expected_protoc="$(python3 tests/etcd/protoc-path.py 2>/dev/null)"; then
    env_fail PROTOC_UNAVAILABLE "could not resolve pinned vendored protoc"
  fi
  if [ -n "${PROTOC:-}" ]; then
    if [ "$(realpath "$PROTOC")" != "$(realpath "$expected_protoc")" ]; then
      env_fail PROTOC_MISMATCH "ambient PROTOC is not the pinned vendored binary"
    fi
  fi
  export PROTOC="$expected_protoc"
  protoc_version_status=0
  protoc_version="$(fixture_guarded_command "$PROTOC" --version)" || protoc_version_status=$?
  if [[ "$protoc_version_status" -eq 122 ]]; then
    env_fail ADMISSION_CLOSED "fixture admission closed before protoc version"
  fi
  [ "$protoc_version" = "libprotoc 31.1" ] \
    || env_fail PROTOC_VERSION "unexpected protoc version"

  export QUERVANT_D02_REAL_ETCD=1
  export QUERVANT_D03_REAL_ETCD=1
  export CARGO_TERM_COLOR=never

  echo "== etcd version =="
  version_status=0
  fixture_guarded_command "$etcd_bin" --version || version_status=$?
  if [[ "$version_status" -eq 122 ]]; then
    env_fail ADMISSION_CLOSED "fixture admission closed before etcd version"
  elif [[ "$version_status" -ne 0 ]]; then
    env_fail ETCD_VERSION_FAILED "etcd version command failed"
  fi

  if [[ "$fixture_supervised" == "1" ]]; then
    prebuild_status=0
    run_sanitized cargo test --locked -p quervant-distributed --all-targets --all-features --no-run >/dev/null || prebuild_status=$?
    if [[ "$prebuild_status" -ne 0 ]]; then
      unknown_fail BUILD_FAILED "$prebuild_status" "prebuild of etcd target configuration failed with status ${prebuild_status}"
    fi
    fixture_phase "post-prebuild" || env_fail CAPACITY_UNAVAILABLE "fixture capacity check failed after prebuild"
    export QUERVANT_D02_ETCD_BIN="/opt/quervant-fixture/etcd-fixture/etcd-v3.6.17-linux-amd64/etcd"
    export QUERVANT_D02_ETCDCTL_BIN="/opt/quervant-fixture/etcd-fixture/etcd-v3.6.17-linux-amd64/etcdctl"
    fixture_env_file="${QUERVANT_FIXTURE_SESSION_DIR}/fixture.env"
    if ! python3 "${repo_root}/tests/fixture/supervisor.py" start \
      --capability "${QUERVANT_FIXTURE_CAPABILITY}" --env-out "$fixture_env_file"; then
      env_fail WORKER_STARTUP_FAILED "owned etcd fixture worker startup failed"
    fi
    # shellcheck disable=SC1090
    set -a
    . "$fixture_env_file"
    set +a
    fixture_owner_token="${QUERVANT_FIXTURE_RESOURCE_OWNER:-}"
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="${repo_root}/tests/fixture/cargo-worker-runner.py"
  else
    export QUERVANT_D02_ETCD_BIN="$etcd_bin"
    export QUERVANT_D02_ETCDCTL_BIN="$etcdctl_bin"
  fi

  if [ "$mode" != active-smoke ]; then
  echo "== Real etcd catalog integration tests =="
  local catalog_listing catalog_cases active_catalog_case
  run_discovery_required "catalog" "catalog discovery failed" --test catalog_etcd
  catalog_listing="$discovered_listing"
  catalog_cases="$(extract_listed_cases "$catalog_listing")"
  check_nonempty_unique_cases "catalog_etcd target" "$catalog_cases" MISSING_OR_DUPLICATE_CASE
  active_catalog_case="$(select_d05_case "$catalog_cases" \
    active_real_catalog_views_rename_and_refusals "active catalog case")" \
    || test_fail MISSING_ACTIVE_CASE "active catalog case is missing or duplicated"
  printf '%s\n' "$active_catalog_case"
  run_broad_target "catalog_etcd" "$catalog_cases" \
    --test catalog_etcd -- --ignored --test-threads=1

  # D05-D: discover the ignored reader-report case from the same target before
  # the broad serial control suite executes it. Ordinary (non-ignored) listing
  # entries are not an execution proof and must not satisfy this selection.
  echo "== Discover D05-D real reader-report case =="
  local control_listing control_cases control_all_cases control_count control_status=0
  run_sanitized_capture cargo test --locked -p quervant-distributed --test control_etcd \
    -- --list --ignored || control_status=$?
  control_listing="$capture_output"
  require_discovery_status "D05-D control case discovery failed" "$control_status"
  control_all_cases="$(extract_listed_cases "$control_listing")"
  control_cases="$(printf '%s\n' "$control_all_cases" \
    | grep -E '(^|::)reader_report_real_etcd_tag4_replay_stale_and_lease_loss$' || true)"
  control_count="$(printf '%s\n' "$control_cases" | sed '/^$/d' | wc -l | tr -d ' ')"
  if [ "$control_count" -ne 1 ]; then
    printf 'run.sh: expected exactly one ignored D05-D control case, found %s\n' \
      "$control_count" >&2
    test_fail DISCOVERY_FAILED "expected exactly one ignored D05-D control case"
  fi
  check_nonempty_unique_cases "control_etcd target" "$control_all_cases" \
    MISSING_OR_DUPLICATE_CASE
  printf '%s\n' "$control_cases"

  echo "== Real etcd coordinator integration tests =="
  run_broad_target "control_etcd" "$control_all_cases" \
    --test control_etcd -- --ignored --test-threads=1

  echo "== Real etcd provisioning integration tests =="
  local provisioning_listing provisioning_cases
  run_discovery_required "provisioning" "provisioning discovery failed" --test provisioning_etcd
  provisioning_listing="$discovered_listing"
  provisioning_cases="$(extract_listed_cases "$provisioning_listing")"
  check_nonempty_unique_cases "provisioning_etcd target" "$provisioning_cases" \
    MISSING_OR_DUPLICATE_CASE
  run_broad_target "provisioning_etcd" "$provisioning_cases" \
    --test provisioning_etcd -- --ignored --test-threads=1

  echo "== Real etcd writer-grant allocation integration tests =="
  local grant_listing grant_cases active_grant_case
  run_discovery_required "grant" "grant discovery failed" --test grant_etcd
  grant_listing="$discovered_listing"
  grant_cases="$(extract_listed_cases "$grant_listing")"
  check_nonempty_unique_cases "grant_etcd target" "$grant_cases" \
    MISSING_OR_DUPLICATE_CASE
  active_grant_case="$(select_d05_case "$grant_cases" \
    active_real_grant_allocation_and_missing_domain "active grant case")" \
    || test_fail MISSING_ACTIVE_CASE "active grant case is missing or duplicated"
  printf '%s\n' "$active_grant_case"
  run_broad_target "grant_etcd" "$grant_cases" \
    --test grant_etcd -- --ignored --test-threads=1

  # D05: fail-closed discovery of every ignored enrolment_real_* case in both
  # the integration target and the in-crate real fault target before serial
  # execution. Either missing/zero discovery result is a hard failure.
  echo "== Discover D05 enrolment integration cases =="
  local enrollment_listing enrollment_cases case_name duplicates enrollment_status=0
  run_sanitized_capture cargo test --locked -p quervant-distributed \
    --test enrollment_etcd -- --list --ignored || enrollment_status=$?
  enrollment_listing="$capture_output"
  require_discovery_status "enrolment case discovery failed" "$enrollment_status"
  enrollment_cases="$(printf '%s\n' "$enrollment_listing" \
    | sed -n 's/^\(.*enrollment_real_[A-Za-z0-9_]*\): test$/\1/p')"
  [ -n "$enrollment_cases" ] \
    || test_fail DISCOVERY_FAILED "no ignored enrollment_real_* case discovered"
  duplicates="$(printf '%s\n' "$enrollment_cases" | sort | uniq -d)"
  [ -z "$duplicates" ] \
    || test_fail DISCOVERY_FAILED "duplicate discovered D05 cases: $duplicates"
  printf '%s\n' "$enrollment_cases"

  echo "== Discover D05 in-crate real fault cases =="
  local lib_listing lib_cases activation_lib_cases lib_status=0
  run_sanitized_capture cargo test --locked -p quervant-distributed \
    --lib -- --list --ignored || lib_status=$?
  lib_listing="$capture_output"
  require_discovery_status "in-crate enrolment case discovery failed" "$lib_status"
  lib_cases="$(printf '%s\n' "$lib_listing" \
    | sed -n 's/^\(.*enrollment_real_[A-Za-z0-9_]*\): test$/\1/p')"
  [ -n "$lib_cases" ] \
    || test_fail DISCOVERY_FAILED "no ignored in-crate enrollment_real_* case discovered"
  duplicates="$(printf '%s\n' "$lib_cases" | sort | uniq -d)"
  [ -z "$duplicates" ] \
    || test_fail DISCOVERY_FAILED "duplicate discovered in-crate D05 cases: $duplicates"
  printf '%s\n' "$lib_cases"
  activation_lib_cases="$(printf '%s\n' "$lib_listing" \
    | sed -n 's/^\(.*activation_transition_real_etcd_[A-Za-z0-9_]*\): test$/\1/p')"
  [ -n "$activation_lib_cases" ] \
    || test_fail DISCOVERY_FAILED "no ignored in-crate activation_transition_real_etcd_* case discovered"
  duplicates="$(printf '%s\n' "$activation_lib_cases" | sort | uniq -d)"
  [ -z "$duplicates" ] \
    || test_fail DISCOVERY_FAILED "duplicate discovered in-crate activation cases: $duplicates"
  printf '%s\n' "$activation_lib_cases"

  if [ "$mode" = enrollment-smoke ]; then
    case_name="$(select_d05_case "$enrollment_cases" \
      enrollment_real_etcd_durable_binding_rbac_and_denial "smoke case")" \
      || test_fail DISCOVERY_FAILED "smoke case not uniquely discovered"
    echo "== D05 enrolment smoke: $case_name =="
    run_d05_exact "smoke $case_name" "$work/d05-smoke-integration.log" \
      --test enrollment_etcd "$case_name" || exit $?
    case_name="$(select_d05_case "$lib_cases" \
      enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit \
      "in-crate smoke case")" || test_fail DISCOVERY_FAILED "in-crate smoke case not uniquely discovered"
    echo "== D05 enrolment fault smoke: $case_name =="
    run_d05_exact "in-crate smoke $case_name" "$work/d05-smoke-lib.log" \
      --lib "$case_name" || exit $?
    pass_exit ENROLLMENT_SMOKE_PASSED
  fi

  echo "== Real etcd D05 enrolment integration tests =="
  local exact_index=0
  while IFS= read -r case_name; do
    [ -n "$case_name" ] || continue
    exact_index=$((exact_index + 1))
    run_d05_exact "integration $case_name" "$work/d05-integration-$exact_index.log" \
      --test enrollment_etcd "$case_name" || exit $?
  done <<< "$enrollment_cases"

  echo "== Real etcd D05 in-crate enrolment fault tests =="
  exact_index=0
  while IFS= read -r case_name; do
    [ -n "$case_name" ] || continue
    exact_index=$((exact_index + 1))
    run_d05_exact "in-crate $case_name" "$work/d05-lib-$exact_index.log" \
      --lib "$case_name" || exit $?
  done <<< "$lib_cases"

  echo "== Real etcd D05-H3 activation transition tests =="
  exact_index=0
  while IFS= read -r case_name; do
    [ -n "$case_name" ] || continue
    exact_index=$((exact_index + 1))
    run_d05_exact "activation $case_name" "$work/d05-activation-$exact_index.log" \
      --lib "$case_name" || exit $?
  done <<< "$activation_lib_cases"
  pass_exit PASSED
  fi

  if [ "$mode" = active-smoke ]; then
    local active_catalog_listing active_catalog_cases active_catalog_case
    local active_grant_listing active_grant_cases active_grant_case
    run_discovery_required "D05-H catalog case" "D05-H catalog case discovery failed" --test catalog_etcd
    active_catalog_listing="$discovered_listing"
    active_catalog_cases="$(extract_listed_cases "$active_catalog_listing")"
    check_nonempty_unique_cases "D05-H catalog target" "$active_catalog_cases" \
      MISSING_ACTIVE_CASE
    active_catalog_case="$(select_d05_case "$active_catalog_cases" \
      active_real_catalog_views_rename_and_refusals "active catalog smoke case")" \
      || test_fail MISSING_ACTIVE_CASE "active catalog case is missing or duplicated"
    run_discovery_required "D05-H grant case" "D05-H grant case discovery failed" --test grant_etcd
    active_grant_listing="$discovered_listing"
    active_grant_cases="$(extract_listed_cases "$active_grant_listing")"
    check_nonempty_unique_cases "D05-H grant target" "$active_grant_cases" \
      MISSING_ACTIVE_CASE
    active_grant_case="$(select_d05_case "$active_grant_cases" \
      active_real_grant_allocation_and_missing_domain "active grant smoke case")" \
      || test_fail MISSING_ACTIVE_CASE "active grant case is missing or duplicated"
    echo "== D05-H Active smoke: $active_catalog_case =="
    run_d05_exact "active catalog" "$work/active-catalog.log" \
      --test catalog_etcd "$active_catalog_case" || exit $?
    echo "== D05-H Active smoke: $active_grant_case =="
    run_d05_exact "active grant" "$work/active-grant.log" \
      --test grant_etcd "$active_grant_case" || exit $?
    pass_exit ACTIVE_SMOKE_PASSED
  fi

}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
