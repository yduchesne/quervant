#!/usr/bin/env bash
# D04-P2 fail-closed combined runner: owned three-member etcd plus real RustFS.
#
# Installs the pinned official etcd v3.6.17 release into an owned temporary
# directory, resolves the pinned vendored protoc, and invokes the existing
# RustFS runner in `--publication` mode. The RustFS runner owns or uses its
# complete five-variable service contract and the Rust target owns the etcd
# cluster. A missing prerequisite, partial environment or failed Cargo result is
# a non-zero failure, never a SKIP-success.
#
# Usage:
#   tests/distributed/run-publication.sh
#   tests/distributed/run-publication.sh --integration-smoke
#   tests/distributed/run-publication.sh --authority-smoke
#   tests/distributed/run-publication.sh --authority-rpc-smoke
#   tests/distributed/run-publication.sh --reader-smoke
#   tests/distributed/run-publication.sh --writer-smoke
#   tests/distributed/run-publication.sh --writer-f2-smoke
#   tests/distributed/run-publication.sh --lifecycle-smoke
#   tests/distributed/run-publication.sh --lifecycle-integration-smoke
#   tests/distributed/run-publication.sh --host-smoke
#   tests/distributed/run-publication.sh --active-smoke
#   tests/distributed/run-publication.sh --activation-evidence-smoke
#
# The no-argument form is the mandatory combined runner. The optional
# `--integration-smoke` form uses the same owned-service and toolchain setup but
# selects only the D04-I R2 real-boundary case. `--authority-smoke` selects only
# the D05-E R1 publication-service case. `--reader-smoke` selects the D05-C R01,
# R05b and R07-R11 reader cases for incremental feedback.
set -euo pipefail
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root_early="$(cd "${script_dir}/../.." && pwd)"
if [[ "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" && -z "${QUERVANT_FIXTURE_ACTIVE:-}" ]]; then
  supplied_marker=0
  for supplied_var in QUERVANT_RUSTFS_ENDPOINT QUERVANT_RUSTFS_REGION QUERVANT_RUSTFS_BUCKET QUERVANT_RUSTFS_ACCESS_KEY QUERVANT_RUSTFS_SECRET_KEY RUSTFS_ACCESS_KEY RUSTFS_SECRET_KEY; do
    if [[ -n "${!supplied_var:-}" ]]; then supplied_marker=1; fi
  done
  exec env QUERVANT_FIXTURE_EXTERNAL_SUPPLIED="$supplied_marker" \
    python3 "${repo_root_early}/tests/fixture/supervisor.py" exec --profile publication -- \
    bash "${BASH_SOURCE[0]}" "$@"
fi
fixture_supervised=0
fixture_parent_resources=0
result_outcome="UNSET"
result_reason="UNSET"
result_exit=0
case_log=""
recovered_case_log=""
artifact_dir=""
standalone_artifact_dir=""
standalone_artifact_identity=""
case_log_identity=""
recovered_case_log_identity=""
child_artifact_arg=""
work=""
case_log_overflow=0
setup_failure_code=""
setup_cleanup_failed=0
readonly CASE_LOG_MAX_BYTES=65536

record_case() {
  local case_id="$1" status="$2" error_code="${3:-}" source="$4" context="${5:-}"
  [[ -n "$case_log" ]] || return 0
  local line existing
  line="$(printf '%s\t%s\t%s\t%s\t%s\n' \
    "$case_id" "$status" "$error_code" "$source" "$context")"
  existing="$(wc -c < "$case_log" 2>/dev/null || printf '65536')"
  if [[ "$existing" =~ ^[0-9]+$ ]] && (( existing + ${#line} > CASE_LOG_MAX_BYTES )); then
    case_log_overflow=1
    printf 'run-publication.sh: private case evidence exceeds its byte bound\n' >&2
    return 0
  fi
  printf '%s\n' "$line" >> "$case_log"
}
append_case_log_text() {
  local text="$1" existing bytes
  existing="$(wc -c < "$case_log" 2>/dev/null || printf '65536')"
  bytes="$(printf '%s\n' "$text" | wc -c 2>/dev/null || printf '65536')"
  if [[ ! "$existing" =~ ^[0-9]+$ || ! "$bytes" =~ ^[0-9]+$ ]]     || (( existing + bytes > CASE_LOG_MAX_BYTES )); then
    case_log_overflow=1
    printf 'run-publication.sh: private case evidence exceeds its byte bound\n' >&2
    return 1
  fi
  printf '%s\n' "$text" >> "$case_log"
}
fail() {
  printf 'run-publication.sh: %s\n' "$*" >&2
  if [[ "$result_outcome" == "UNSET" ]]; then
    result_outcome="UNKNOWN"
    result_reason="${RESULT_REASON:-UNCLASSIFIED_FAILURE}"
    result_exit=1
  fi
  exit "${result_exit:-1}"
}
env_fail() {
  printf 'run-publication.sh: %s\n' "$*" >&2
  result_outcome="ENVIRONMENT_FAILURE"
  result_reason="${RESULT_REASON:-ENVIRONMENT_PREREQUISITE}"
  result_exit=2
  exit 2
}
usage_fail() {
  printf '%s\n' "usage: run-publication.sh [--integration-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke|--lifecycle-smoke|--lifecycle-integration-smoke|--host-smoke|--active-smoke|--activation-evidence-smoke]" >&2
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
  printf 'run-publication.sh: %s\n' "$message" >&2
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
  printf 'run-publication.sh: %s\n' "$message" >&2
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
  if [[ -n "$work" ]]; then
    rm -rf -- "$work" || cleanup_status=1
  fi
  if [[ "${fixture_supervised}" == "1" && "${fixture_parent_resources:-0}" != "1" ]]; then
    if ! python3 "${repo_root}/tests/fixture/supervisor.py" verify-cleanup \
      --capability "${QUERVANT_FIXTURE_CAPABILITY}"; then
      cleanup_status=1
    fi
  fi
  return "$cleanup_status"
}
finish_exit() {
  local status=$?
  trap - EXIT
  set +e
  local cleanup_status=0
  fixture_cleanup || cleanup_status=$?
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
      record_case "fixture_cleanup" FAIL "CLEANUP_FAILED" "tests/distributed/run-publication.sh" "owned fixture cleanup or removal verification failed"
      cleanup_row_recorded=1
    fi
    printf 'run-publication.sh: owned fixture cleanup or removal verification failed\n' >&2
    if [[ "$outcome" == "PASS" ]]; then
      outcome="ENVIRONMENT_FAILURE"
      reason="CLEANUP_FAILED"
      exit_code=2
    fi
  fi
  if [[ -z "$artifact_dir" ]]; then
    if [[ "$cleanup_status" -ne 0 ]]; then
      printf 'run-publication.sh: owned setup cleanup uncertain; residual may remain\n' >&2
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
        if python3 tests/qa/run_artifact.py validate-cases --file "$case_log" --require-pass >/dev/null 2>&1; then
          case_log_valid=1
        fi
      elif python3 tests/qa/run_artifact.py validate-cases --file "$case_log" >/dev/null 2>&1; then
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
    printf '%s\n' "run-publication.sh: owned case evidence is missing or invalid" >&2
    local recovery_code=""
    local recovery_status=0
    if [[ -n "$case_log" && -n "$case_log_identity" ]]; then
      if recovered_case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-publication-recovered.XXXXXX")"; then
        if ! chmod 600 "$recovered_case_log" \
          || ! recovered_case_log_identity="$(python3 tests/qa/run_artifact.py record-identity --path "$recovered_case_log")"; then
          recovered_case_log_identity=""
          cleanup_status=1
          setup_cleanup_failed=1
          printf 'run-publication.sh: could not record recovered case evidence identity\n' >&2
        fi
      else
        recovered_case_log=""
      fi
    fi
    if [[ -n "$case_log" && -n "$case_log_identity" && -n "$recovered_case_log" && -n "$recovered_case_log_identity" ]]; then
      local -a recovery_args=(recover-cases --file "$case_log" --output "$recovered_case_log" --source tests/distributed/run-publication.sh)
      if [[ "$case_log_overflow" -ne 0 ]]; then
        recovery_args+=(--overflow)
      fi
      recovery_code="$(python3 tests/qa/run_artifact.py "${recovery_args[@]}")" || recovery_status=$?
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
      printf 'run-publication.sh: owned case evidence recovery failed; retaining established result\n' >&2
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
    --source tests/distributed/run-publication.sh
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
  python3 tests/qa/run_artifact.py "${finalize_args[@]}" || finalize_status=$?
  exit "$finalize_status"
}
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"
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
  fixture_guarded_command "$@" 2>&1 | python3 tests/qa/run_artifact.py filter-output
  pipeline_status=("${PIPESTATUS[@]}")
  set -e
  child_status="${pipeline_status[0]:-1}"
  filter_status="${pipeline_status[1]:-1}"
  if [[ "$filter_status" -ne 0 ]]; then
    printf 'run-publication.sh: sanitized output filter failed (status %s)\n' "$filter_status" >&2
    result_outcome="UNKNOWN"
    result_reason="OUTPUT_FILTER_FAILED"
    result_exit=3
    exit 3
  fi
  if [[ "$child_status" -eq 122 ]]; then
    RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before command launch"
  fi
  return "$child_status"
}
run_child_sanitized() {
  run_sanitized "$@"
}
stage_dir="${QUERVANT_FIXTURE_STAGE_DIR:-}"
early_supervised=0
if [[ -n "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
  early_supervised=1
fi
if [[ -n "${CODEGRINDER_CHECK_ARTIFACT_DIR+x}" ]]; then
  artifact_dir="${CODEGRINDER_CHECK_ARTIFACT_DIR}"
  if [[ -z "$artifact_dir" ]]; then
    printf 'run-publication.sh: CODEGRINDER_CHECK_ARTIFACT_DIR is set but empty\n' >&2
    exit 2
  fi
  if ! python3 tests/qa/run_artifact.py validate-dir "$artifact_dir"; then
    printf 'run-publication.sh: CODEGRINDER_CHECK_ARTIFACT_DIR is not an owned private directory\n' >&2
    exit 2
  fi
elif [[ "$early_supervised" == "1" && -n "$stage_dir" ]]; then
  artifact_dir="$stage_dir"
  if ! python3 tests/qa/run_artifact.py validate-dir "$artifact_dir"; then
    printf 'run-publication.sh: staged artifact directory is not private\n' >&2
    exit 2
  fi
fi
trap finish_exit EXIT
trap 'result_outcome="UNKNOWN"; result_reason="INTERRUPTED"; result_exit=3; exit 3' TERM INT
if [[ -z "$artifact_dir" ]]; then
  standalone_status=0
  standalone_artifact_dir="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-publication-artifact.XXXXXX" 2>/dev/null)" || standalone_status=$?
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
setup_status=0
case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-publication-cases.XXXXXX" 2>/dev/null)" || setup_status=$?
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

if [ "$#" -gt 1 ]; then
  usage_fail
fi
mode="full"
if [ "$#" -eq 1 ]; then
  case "$1" in
    --integration-smoke) mode="integration-smoke" ;;
    --authority-smoke) mode="authority-smoke" ;;
    --authority-rpc-smoke) mode="authority-rpc-smoke" ;;
    --reader-smoke) mode="reader-smoke" ;;
    --writer-smoke) mode="writer-smoke" ;;
    --writer-f2-smoke) mode="writer-f2-smoke" ;;
    --lifecycle-smoke) mode="lifecycle-smoke" ;;
    --lifecycle-integration-smoke) mode="lifecycle-integration-smoke" ;;
    --host-smoke) mode="host-smoke" ;;
    --active-smoke) mode="active-smoke" ;;
    --activation-evidence-smoke) mode="activation-evidence-smoke" ;;
    *)
      usage_fail
      ;;
  esac
fi

case "$(rustc --version)" in
  "rustc 1.98.1 "*) ;;
  *)
    RESULT_REASON=TOOLCHAIN_MISMATCH env_fail "rustc must be 1.98.1"
    ;;
esac
case "$(cargo --version)" in
  "cargo 1.98.1 "*) ;;
  *)
    RESULT_REASON=TOOLCHAIN_MISMATCH env_fail "cargo must be 1.98.1"
    ;;
esac
[ "$(uname -s)" = "Linux" ] || {
  RESULT_REASON=UNSUPPORTED_PLATFORM env_fail "only Linux is qualified"
}
[ "$(uname -m)" = "x86_64" ] || {
  RESULT_REASON=UNSUPPORTED_PLATFORM env_fail "only x86_64 is qualified"
}

if [[ -n "${QUERVANT_FIXTURE_ACTIVE:-}" && "${QUERVANT_FIXTURE_LEGACY_EXTERNAL:-0}" != "1" ]]; then
  fixture_supervised=1
  if python3 "${repo_root}/tests/fixture/supervisor.py" has-provider \
    --capability "${QUERVANT_FIXTURE_CAPABILITY}"; then
    fixture_parent_resources=1
  fi
fi
if [[ "$fixture_supervised" == "1" ]]; then
  supplied_present=0
  for supplied_var in QUERVANT_RUSTFS_ENDPOINT QUERVANT_RUSTFS_REGION QUERVANT_RUSTFS_BUCKET QUERVANT_RUSTFS_ACCESS_KEY QUERVANT_RUSTFS_SECRET_KEY RUSTFS_ACCESS_KEY RUSTFS_SECRET_KEY; do
    if [[ -n "${!supplied_var:-}" ]]; then
      supplied_present=1
    fi
  done
  if [[ "$supplied_present" -eq 1 || "${QUERVANT_FIXTURE_EXTERNAL_SUPPLIED:-0}" == "1" ]]; then
    if [[ "$fixture_parent_resources" -ne 1 ]] \
      || ! python3 "${repo_root}/tests/fixture/supervisor.py" attach-provider \
        --capability "${QUERVANT_FIXTURE_CAPABILITY}" --env-out "${QUERVANT_FIXTURE_SESSION_DIR}/attach.env"; then
      rm -f "${QUERVANT_FIXTURE_SESSION_DIR}/attach.env"
      RESULT_REASON=UNBOUNDED_EXTERNAL_PROVIDER env_fail "bounded run refuses a supplied provider without a verified dedicated enforced boundary"
    fi
    rm -f "${QUERVANT_FIXTURE_SESSION_DIR}/attach.env"
  fi
fi
fixture_phase "pre-etcd-install" || {
  RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before etcd installation"
}
tmp_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
setup_failure_code="WORK_SETUP_FAILED"
work="$(mktemp -d "$tmp_root/quervant-publication.XXXXXX")"
setup_failure_code=""
# historical cleanup contract: trap 'rm -rf -- "$work"' EXIT (finish_exit removes it too)

if [[ "$fixture_supervised" == "1" ]]; then
  etcd_fixture_dir="${QUERVANT_FIXTURE_WORK_ROOT}/etcd-fixture"
  mkdir -p "$etcd_fixture_dir"
else
  etcd_fixture_dir="$work/fixture"
  mkdir "$etcd_fixture_dir"
fi
echo "== install pinned etcd fixture =="
install_status=0
install_out="$(fixture_guarded_command bash tests/etcd/install-fixture.sh "$etcd_fixture_dir" 2>&1)" || install_status=$?
if [[ "$install_status" -eq 122 ]]; then
  RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before etcd installation"
fi
if [[ "$install_status" -ne 0 ]]; then
  RESULT_REASON=ETCD_INSTALL_FAILED env_fail "pinned etcd fixture installation failed"
fi
printf 'pinned etcd fixture installed\n'
etcd_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcd_bin=//p')"
etcdctl_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcdctl_bin=//p')"
[ -n "$etcd_bin" ] || {
  RESULT_REASON=ETCD_INSTALL_FAILED env_fail "missing etcd_bin"
}
[ -n "$etcdctl_bin" ] || {
  RESULT_REASON=ETCD_INSTALL_FAILED env_fail "missing etcdctl_bin"
}

echo "== resolve pinned vendored protoc =="
fetch_status=0
run_sanitized cargo fetch --locked || fetch_status=$?
if [[ "$fetch_status" -ne 0 ]]; then
  if [[ "$fetch_status" -lt 1 || "$fetch_status" -gt 123 ]]; then
    printf 'run-publication.sh: cargo fetch --locked failed with abnormal status %s\n' "$fetch_status" >&2
    result_outcome="UNKNOWN"
    result_reason="ABNORMAL_CHILD_EXIT"
    result_exit=3
    exit 3
  fi
  RESULT_REASON=CARGO_FETCH_FAILED env_fail "cargo fetch --locked failed"
fi
if ! expected_protoc="$(python3 tests/etcd/protoc-path.py 2>/dev/null)"; then
  RESULT_REASON=PROTOC_UNAVAILABLE env_fail "could not resolve pinned vendored protoc"
fi
if [ -n "${PROTOC:-}" ] && [ "$(realpath "$PROTOC")" != "$(realpath "$expected_protoc")" ]; then
  RESULT_REASON=PROTOC_MISMATCH env_fail "ambient PROTOC is not the pinned vendored binary"
fi
export PROTOC="$expected_protoc"
protoc_version_status=0
protoc_version="$(fixture_guarded_command "$PROTOC" --version)" || protoc_version_status=$?
if [[ "$protoc_version_status" -eq 122 ]]; then
  RESULT_REASON=ADMISSION_CLOSED env_fail "fixture admission closed before protoc version"
fi
[ "$protoc_version" = "libprotoc 31.1" ] || {
  RESULT_REASON=PROTOC_VERSION env_fail "unexpected protoc version"
}

if [[ "$fixture_supervised" == "1" ]]; then
  export QUERVANT_D02_ETCD_BIN="/opt/quervant-fixture/etcd-fixture/etcd-v3.6.17-linux-amd64/etcd"
  export QUERVANT_D02_ETCDCTL_BIN="/opt/quervant-fixture/etcd-fixture/etcd-v3.6.17-linux-amd64/etcdctl"
else
  export QUERVANT_D02_ETCD_BIN="$etcd_bin"
  export QUERVANT_D02_ETCDCTL_BIN="$etcdctl_bin"
fi
export QUERVANT_D02_REAL_ETCD=1
export QUERVANT_D03_REAL_ETCD=1
export CARGO_TERM_COLOR=never
# The combined target's orchestration future needs an explicit bounded stack.
export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"

echo "== etcd version =="
run_sanitized "$etcd_bin" --version || {
  RESULT_REASON=ETCD_VERSION_FAILED env_fail "etcd version command failed"
}
fixture_phase "pre-child" || {
  RESULT_REASON=CAPACITY_UNAVAILABLE env_fail "fixture capacity check failed before delegated runner"
}

echo "== D04-P2/D04-I publication initialization (owned etcd + RustFS) =="
readonly -a DELEGATED_I_SMOKE_CASES=(
  control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views
)
readonly -a DELEGATED_AUTHORITY_SMOKE_CASES=(
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r1_publishes_and_historically_reconciles
)
readonly -a DELEGATED_AUTHORITY_RPC_SMOKE_CASES=(
  control::tests::publication_g2::authority_rpc_real::authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile
)
readonly -a DELEGATED_READER_SMOKE_CASES=(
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
readonly -a DELEGATED_WRITER_SMOKE_CASES=(
  local::writer_real::writer_real_r01_empty_install_cold_open_and_healthy_reconcile
  local::writer_real::writer_real_r02_committed_open_restores_documents_and_mutation_state
  local::writer_real::writer_real_r03_denied_allocation_install_and_single_evidence_refusals
  local::writer_real::writer_real_r04_parked_get_gate_change_discards_and_cleans
  local::writer_real::writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup
  local::writer_real::writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans
  local::writer_real::writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base
)
readonly -a DELEGATED_WRITER_F2_SMOKE_CASES=(
  local::writer_real::writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet
  local::writer_real::writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout
  local::writer_real::writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms
  local::writer_real::writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms
  local::writer_real::writer_real_f2_r12_takeover_owner_change_and_recovery_handoff
  local::writer_real::writer_real_f2_r13_materialization_limit_and_same_shard_serialization
  local::writer_real::writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine
  local::writer_real::writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state
)
readonly -a DELEGATED_PUBLICATION_TARGET_CASES=(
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
readonly -a DELEGATED_G2_CASES=(
  control::tests::publication_g2_real::publication_g2_real_r01_publishes_two_generations_on_real_services
  control::tests::publication_g2_real::publication_g2_real_r02_takeover_and_closed_gate_fence_the_single_cas
  control::tests::publication_g2_real::publication_g2_real_r03_lost_acknowledgments_reconcile_against_root_observations
  control::tests::publication_g2_real::publication_g2_real_r04_corrupt_candidate_is_rejected_before_any_cas
  control::tests::publication_g2_real::publication_g2_real_r05_recovery_generation_barrier_preserves_and_advances
  control::tests::publication_g2_real::publication_g2_real_r06_publication_before_begin_preserves_the_winner
  control::tests::publication_g2_real::publication_g2_real_r07_post_barrier_faults_never_reset_and_resume
  control::tests::publication_g2_real::publication_g2_real_r08_closed_phases_refuse_and_resume
  control::tests::publication_g2_real::publication_g2_real_r09_begin_and_finish_acknowledgment_loss
  control::tests::publication_g2_real::publication_g2_real_r10_reconcile_acknowledgment_loss
  control::tests::publication_g2_real::publication_g2_real_r11_revision_exhaustion_never_submits_pointer_cas
  control::tests::publication_g2_real::publication_g2_real_r12_reconciling_requires_exact_recovering_authority
)
readonly -a DELEGATED_I_CASES=(
  control::tests::publication_g2_real::publication_i_real_r01_initial_domains_precede_grants
  control::tests::publication_g2_real::publication_i_real_r02_owner_takeover_preserves_generation_and_opens_both_views
  control::tests::publication_g2_real::publication_i_real_r03_single_winner_per_base_in_both_legal_orders
  control::tests::publication_g2_real::publication_i_real_r04_ambiguous_submission_reconciles_exact_history
  control::tests::publication_g2_real::publication_i_real_r05_failover_resumes_exact_recovery_operation
  control::tests::publication_g2_real::publication_i_real_r06_barrier_fences_both_orders_and_reopens_exactly
)
readonly -a DELEGATED_SERVICE_CASES=(
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r1_publishes_and_historically_reconciles
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r2_refuses_before_any_dispatch_or_cas
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r3_uncertainty_conflict_and_corrupt_history
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r4_exclusive_turn_and_due_renewal
  control::tests::publication_g2_real::publication_service_real::publication_service_real_r5_failed_renewal_reconciles_historical_before_reacquisition
)
readonly -a DELEGATED_AUTHORITY_RPC_CASES=(
  control::tests::publication_g2::authority_rpc_real::authority_rpc_real_t7_cross_process_publish_takeover_and_reconcile
)
readonly -a DELEGATED_READER_CASES=(
  local::reader_real::reader_real_r01_empty_first_commit_actual_docs
  local::reader_real::reader_real_r02_exact_cold_wrong_manifest_generation
  local::reader_real::reader_real_r03_owner_only_and_divergent_equal_generation
  local::reader_real::reader_real_r04_interrupted_bootstrap_and_stale_completion
  local::reader_real::reader_real_r05_pins_overlap_and_full_capacity_rollover
  local::reader_real::reader_real_r05b_two_slot_overlap_and_private_parents
  local::reader_real::reader_real_r06_closed_gate_lost_enrollment_and_drain
  local::reader_real::reader_real_r07_provisioning_refuses_then_first_commit_opens
  local::reader_real::reader_real_r08_completed_proof_survives_agent_lock_but_not_lease_loss
  local::reader_real::reader_real_r09_foreign_desire_cannot_fence_local_reader
  local::reader_real::reader_real_r10_reopened_recovery_gate_reuses_reader_and_document
  local::reader_real::reader_real_r11_valid_stale_gate_cannot_approve_generation_two_qpub
  local::reader_real::reader_report_real_t7_empty_first_commit_and_stable_replay
  local::reader_real::reader_report_real_t8_stale_identity_and_divergent_pointer
  local::reader_real::reader_report_real_t9_drain_cleanup_and_lease_loss
  local::reader_real::placement_real_d2_guarded_drain_uses_real_owner_and_authority
  local::reader_real::placement_real_d2_p3_committed_replacement_uses_fresh_authority
  local::reader_real::placement_real_d2_release_requires_settled_owner
  local::reader_real::placement_real_d2_target_two_owners_and_probes
  local::reader_real::placement_real_d2_assignment_revision_reassignment_requires_exact_owner
  local::reader_real::placement_real_d2_lost_incarnation_is_not_selected
  local::reader_real::placement_real_d2_duplicate_domain_rejects_new_placement
  local::reader_real::placement_real_d2_distinct_domain_admits_new_placement
  local::reader_real::placement_real_d2_revocation_between_probe_and_cas_conflicts
  local::reader_real::placement_real_d2_leader_lease_loss_and_failover_recover
  local::reader_real::placement_real_d2_majority_quorum_loss_never_commits
)
readonly -a DELEGATED_WRITER_CASES=(
  local::writer_real::writer_real_r01_empty_install_cold_open_and_healthy_reconcile
  local::writer_real::writer_real_r02_committed_open_restores_documents_and_mutation_state
  local::writer_real::writer_real_r03_denied_allocation_install_and_single_evidence_refusals
  local::writer_real::writer_real_r04_parked_get_gate_change_discards_and_cleans
  local::writer_real::writer_real_r05_response_boundary_cancel_retains_charge_until_cleanup
  local::writer_real::writer_real_r06_post_open_stale_grant_recovery_rejects_and_cleans
  local::writer_real::writer_real_r07_valid_recovery_rollover_preserves_empty_and_committed_base
)
readonly -a DELEGATED_WRITER_F2_CASES=(
  local::writer_real::writer_real_f2_r08_publication_confirmation_reopen_replay_and_quiet
  local::writer_real::writer_real_f2_r09_lost_ack_reconciliation_and_predispatch_timeout
  local::writer_real::writer_real_f2_r10_false_success_refuses_confirmation_and_positive_control_confirms
  local::writer_real::writer_real_f2_r11_missing_and_corrupt_qpub_refuse_then_restore_confirms
  local::writer_real::writer_real_f2_r12_takeover_owner_change_and_recovery_handoff
  local::writer_real::writer_real_f2_r13_materialization_limit_and_same_shard_serialization
  local::writer_real::writer_real_f2_r14_cancellation_after_submission_and_cleanup_quarantine
  local::writer_real::writer_real_f2_r15_recovery_barrier_invalidates_grant_and_preserves_state
)
readonly -a DELEGATED_LIFECYCLE_CASES=(
  control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement
  control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release
  control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds
)
readonly -a DELEGATED_HOST_CASES=(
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
readonly -a DELEGATED_LIFECYCLE_INTEGRATION_SMOKE_CASES=(
  host::tests_real::integration_i::integration_i_real_r01_enrollment_empty_committed_active
)
readonly -a DELEGATED_HOST_SMOKE_CASES=(
  host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection
  host::tests_real::host_real_r05_extra_dial_control_rejected_after_retry
  host::tests_real::host_real_r05_skipped_wait_control_rejected_after_retry
  host::tests_real::host_real_r06_slow_bootstrap_interrupted_residue_and_clean_quarantine
  host::tests_real::host_real_r08_shutdown_quarantine_retains_lock_until_task_settlement
  host::tests_real::host_real_r09_live_in_flight_bound_and_recovery
  host::tests_real::host_real_r10_supervisor_worker_completion_and_panic
  control::tests::etcd_channel_real::etcd_channel_real_stalled_transport_invalidates_cached_generation
)
readonly -a DELEGATED_HOST_PROCESS_CASES=(
  host_process_r01_binaries_env_credentials_and_root_contention
)
readonly -a DELEGATED_ACTIVE_CASES=(
  active_real_owner_transfer_publication_and_history
  control::tests::publication_g2_real::active_real_publication_recovery_barrier
  local::reader_real::active_real_reader_writer_observation
)
readonly -a DELEGATED_ACTIVATION_EVIDENCE_CASES=(
  host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes
  host::tests_real::activation_real_r2_degraded_reader_and_missing_role_exact_work
  host::tests_real::activation_real_r3_parked_probe_and_real_denial_refuses
)
readonly -a DELEGATED_ACTIVATION_EVIDENCE_SMOKE_CASES=(
  host::tests_real::activation_real_r1_two_shards_empty_and_committed_real_probes
)
readonly -a DELEGATED_ACTIVATION_TRANSITION_CASES=(
  host::tests_real::activation_transition_real_r1_trusted_host_instruction_empty_and_committed
  host::tests_real::activation_transition_real_r2_host_instruction_degraded_reader
  host::tests_real::activation_transition_real_r3_missing_role_refusal
  host::tests_real::activation_transition_real_r4_first_last_domain_mutations_and_positive_control
  host::tests_real::activation_transition_real_r5_revocation_blocks_activation
  host::tests_real::activation_transition_real_r6_leader_lease_loss_blocks_activation
  host::tests_real::activation_transition_real_r7_race_lost_ack_replay_conflict_and_noop
  host::tests_real::activation_transition_real_r8_d04_publication_history_transfer_and_recovery
)

validate_delegated_roster() {
  local roster_label="$1"
  shift
  local -a expected=("$@")
  local roster_directives
  roster_directives="$(
    printf '%s\n' "$child_cases_text" | awk -F '\t' '
      BEGIN {
        exp_n=0; exp_dup=0
        for (i=1; i<ARGC; i++) {
          id=ARGV[i]; ARGV[i]=""
          if (id=="") continue
          if (id in expected) exp_dup=1
          else { expected[id]=1; order[++exp_n]=id }
        }
        rows=0; missing=0; duplicate=0; unexpected=0
        badstatus=0; malformed=0; details=0
      }
      {
        if (NF != 5) {
          malformed++
          if (details < 64) { print "malformed\trow"; details++ }
          next
        }
        rows++
        id=$1; status=$2
        if (!(id in expected)) {
          unexpected++
          if (details < 64) { print "unexpected\t" id; details++ }
          next
        }
        if (id in seen) {
          duplicate++
          if (details < 64) { print "duplicate\t" id; details++ }
          next
        }
        seen[id]=1
        if (status != "PASS") {
          badstatus++
          if (details < 64) { print "badstatus\t" id "\t" status; details++ }
        }
      }
      END {
        for (i=1; i<=exp_n; i++) {
          if (!(order[i] in seen)) {
            missing++
            if (details < 64) { print "missing\t" order[i]; details++ }
          }
        }
        printf "summary\t%d\t%d\t%d\t%d\t%d\t%d\t%d\t%d\n", rows, exp_n, missing, duplicate, unexpected, badstatus, malformed, exp_dup
      }
    ' "${expected[@]}"
  )"
  local directive
  local -a fields
  local rows=0 exp_n=0 missing=0 duplicate=0 unexpected=0 badstatus=0 malformed=0 exp_dup=0
  while IFS= read -r directive; do
    [[ -n "$directive" ]] || continue
    IFS=$'\t' read -r -a fields <<< "$directive"
    case "${fields[0]:-}" in
      summary)
        rows="${fields[1]:-0}"
        exp_n="${fields[2]:-0}"
        missing="${fields[3]:-0}"
        duplicate="${fields[4]:-0}"
        unexpected="${fields[5]:-0}"
        badstatus="${fields[6]:-0}"
        malformed="${fields[7]:-0}"
        exp_dup="${fields[8]:-0}"
        ;;
      missing)
        record_case "${fields[1]:-delegated_case}" NOT_RUN "MISSING_DELEGATED_CASE" \
          "tests/distributed/run-publication.sh" "delegated child omitted required case"
        ;;
      duplicate)
        record_case "${fields[1]:-delegated_case}" FAIL "MISSING_DELEGATED_CASE" \
          "tests/distributed/run-publication.sh" "delegated child duplicated case"
        ;;
      unexpected)
        record_case "${fields[1]:-delegated_case}" FAIL "UNEXPECTED_DELEGATED_CASE" \
          "tests/distributed/run-publication.sh" "delegated child reported unexpected case"
        ;;
      badstatus)
        record_case "${fields[1]:-delegated_case}" FAIL "DELEGATED_CASE_NOT_PASS" \
          "tests/distributed/run-publication.sh" "delegated child case status ${fields[2]:-UNKNOWN}"
        ;;
    esac
  done <<< "$roster_directives"
  if [[ "$missing" -ne 0 || "$duplicate" -ne 0 || "$unexpected" -ne 0 \
    || "$badstatus" -ne 0 || "$malformed" -ne 0 || "$exp_dup" -ne 0 \
    || "$rows" -ne "$exp_n" || "$exp_n" -ne "${#expected[@]}" ]]; then
    printf 'run-publication.sh: %s delegated case roster mismatch (expected=%s rows=%s missing=%s duplicate=%s unexpected=%s nonpass=%s malformed=%s)\n' \
      "$roster_label" "${#expected[@]}" "$rows" "$missing" "$duplicate" \
      "$unexpected" "$badstatus" "$malformed" >&2
    return 1
  fi
  return 0
}

child_aux="$work/rustfs-child-artifact"
mkdir -m 700 "$child_aux"
if ! python3 tests/qa/run_artifact.py validate-dir "$child_aux"; then
  RESULT_REASON=CHILD_ARTIFACT_SETUP env_fail "could not prepare private delegated artifact directory"
fi
child_status=0
child_outcome=""
child_exit=""
child_reason=""
child_result_valid=0
child_cases_present=0
child_cases_valid=0
child_cases_text=""
case "$mode" in
  integration-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --publication-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  authority-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --authority-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  authority-rpc-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --authority-rpc-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  reader-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --reader-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  writer-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --writer-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  writer-f2-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --writer-f2-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  lifecycle-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --lifecycle-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  lifecycle-integration-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --lifecycle-integration-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  host-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --host-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  active-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --active-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  activation-evidence-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --activation-evidence-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  *)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --publication --artifact-dir "$child_aux" || child_status=$?
    ;;
esac
if [[ -f "$child_aux/result.json" ]]; then
  if child_result="$(python3 tests/qa/run_artifact.py read-result --dir "$child_aux" 2>/dev/null)"; then
    child_result_valid=1
    IFS=$'\t' read -r child_outcome child_exit child_reason <<< "$child_result"
  fi
fi
if [[ -e "$child_aux/cases.json" || -L "$child_aux/cases.json" ]]; then
  child_cases_present=1
  if child_cases_text="$(python3 tests/qa/run_artifact.py emit-cases --dir "$child_aux")"; then
    child_cases_valid=1
  fi
fi
if [[ "$child_status" -ne 0 ]]; then
  if [[ "$child_status" -lt 1 || "$child_status" -gt 123 ]]; then
    record_case "rustfs_child_${mode}" FAIL "CHILD_EXIT_${child_status}" "tests/distributed/run-publication.sh" "delegated real-service runner failed abnormally"
    printf 'run-publication.sh: delegated RustFS child failed with abnormal status %s\n' "$child_status" >&2
    result_outcome="UNKNOWN"
    result_reason="ABNORMAL_CHILD_EXIT"
    result_exit=3
    exit 3
  fi
  if [[ "$child_result_valid" -ne 1 || "$child_exit" != "$child_status" || -z "$child_outcome" || -z "$child_reason" ]]; then
    record_case "rustfs_child_${mode}" FAIL "CHILD_RESULT_MISMATCH" "tests/distributed/run-publication.sh" "delegated result artifact missing or exit mismatch"
    printf 'run-publication.sh: delegated RustFS child result artifact is missing, invalid or mismatched (status %s)\n' "$child_status" >&2
    result_outcome="UNKNOWN"
    result_reason="CHILD_RESULT_MISMATCH"
    result_exit=3
    exit 3
  fi
  child_case_evidence_ok=1
  if [[ "$child_cases_present" -eq 1 && "$child_cases_valid" -ne 1 ]]; then
    child_case_evidence_ok=0
  fi
  if [[ "$child_cases_present" -eq 0 && "$child_outcome" == "TEST_FAILURE" ]]; then
    child_case_evidence_ok=0
  fi
  if [[ "$child_case_evidence_ok" -ne 1 ]]; then
    record_case "rustfs_child_${mode}" FAIL "CHILD_CASES_INVALID" "tests/distributed/run-publication.sh" "delegated child lacks valid private case evidence"
    printf 'run-publication.sh: delegated RustFS child result lacks valid private case evidence (status %s)\n' "$child_status" >&2
    result_outcome="UNKNOWN"
    result_reason="CHILD_CASES_INVALID"
    result_exit=3
    exit 3
  fi
  if [[ "$child_cases_valid" -eq 1 ]]; then
    append_case_log_text "$child_cases_text" || true
  fi
  record_case "rustfs_child_${mode}" FAIL "CHILD_EXIT_${child_status}" "tests/distributed/run-publication.sh" "delegated real-service runner failed"
  printf 'run-publication.sh: delegated RustFS child failed with status %s (outcome=%s reason=%s)\n' \
    "$child_status" "$child_outcome" "$child_reason" >&2
  if [[ "$child_cases_valid" -eq 1 ]]; then
    if ! python3 tests/qa/run_artifact.py failure-summary --dir "$child_aux" >&2; then
      printf 'run-publication.sh: could not format validated child failure summary\n' >&2
    fi
  else
    printf 'run-publication.sh: delegated RustFS child reported no validated case evidence\n' >&2
  fi
  case "$child_outcome" in
    TEST_FAILURE)
      result_outcome="TEST_FAILURE"
      result_reason="CHILD_TEST_FAILURE"
      ;;
    ENVIRONMENT_FAILURE)
      result_outcome="ENVIRONMENT_FAILURE"
      result_reason="CHILD_ENVIRONMENT_FAILURE"
      ;;
    *)
      result_outcome="UNKNOWN"
      result_reason="CHILD_UNKNOWN_FAILURE"
      ;;
  esac
  result_exit="$child_status"
  exit "$child_status"
fi
if [[ "$child_cases_present" -ne 1 || "$child_cases_valid" -ne 1 ]]; then
  record_case "rustfs_child_${mode}" FAIL "CHILD_RESULT_INVALID" "tests/distributed/run-publication.sh" "delegated private cases artifact missing or invalid"
  result_outcome="TEST_FAILURE"
  result_reason="CHILD_RESULT_INVALID"
  result_exit=1
  printf 'run-publication.sh: delegated RustFS child private cases artifact is missing or invalid\n' >&2
  exit 1
fi
if [[ "$child_result_valid" -ne 1 || "$child_outcome" != "PASS" || "$child_exit" != "0" || -z "$child_reason" ]]; then
  record_case "rustfs_child_${mode}" FAIL "CHILD_RESULT_INVALID" "tests/distributed/run-publication.sh" "delegated result artifact invalid"
  result_outcome="TEST_FAILURE"
  result_reason="CHILD_RESULT_INVALID"
  result_exit=1
  printf 'run-publication.sh: delegated RustFS child result artifact is missing or invalid\n' >&2
  exit 1
fi
expected_roster=()
case "$mode" in
  integration-smoke)
    expected_roster=("${DELEGATED_I_SMOKE_CASES[@]}")
    ;;
  authority-smoke)
    expected_roster=("${DELEGATED_AUTHORITY_SMOKE_CASES[@]}")
    ;;
  authority-rpc-smoke)
    expected_roster=("${DELEGATED_AUTHORITY_RPC_SMOKE_CASES[@]}")
    ;;
  reader-smoke)
    expected_roster=("${DELEGATED_READER_SMOKE_CASES[@]}")
    ;;
  writer-smoke)
    expected_roster=("${DELEGATED_WRITER_SMOKE_CASES[@]}")
    ;;
  writer-f2-smoke)
    expected_roster=("${DELEGATED_WRITER_F2_SMOKE_CASES[@]}")
    ;;
  lifecycle-smoke)
    expected_roster=("${DELEGATED_LIFECYCLE_CASES[@]}")
    ;;
  lifecycle-integration-smoke)
    expected_roster=("${DELEGATED_LIFECYCLE_INTEGRATION_SMOKE_CASES[@]}")
    ;;
  host-smoke)
    expected_roster=("${DELEGATED_HOST_SMOKE_CASES[@]}")
    ;;
  active-smoke)
    expected_roster=("${DELEGATED_ACTIVE_CASES[@]}")
    ;;
  activation-evidence-smoke)
    expected_roster=("${DELEGATED_ACTIVATION_EVIDENCE_SMOKE_CASES[@]}")
    ;;
  *)
    expected_roster=(
      "${DELEGATED_PUBLICATION_TARGET_CASES[@]}"
      "${DELEGATED_ACTIVE_CASES[@]}"
      "${DELEGATED_ACTIVATION_EVIDENCE_CASES[@]}"
      "${DELEGATED_ACTIVATION_TRANSITION_CASES[@]}"
      "${DELEGATED_G2_CASES[@]}"
      "${DELEGATED_I_CASES[@]}"
      "${DELEGATED_SERVICE_CASES[@]}"
      "${DELEGATED_AUTHORITY_RPC_CASES[@]}"
      "${DELEGATED_READER_CASES[@]}"
      "${DELEGATED_WRITER_CASES[@]}"
      "${DELEGATED_WRITER_F2_CASES[@]}"
      "${DELEGATED_LIFECYCLE_CASES[@]}"
      "${DELEGATED_HOST_CASES[@]}"
      "${DELEGATED_HOST_PROCESS_CASES[@]}"
    )
    ;;
esac
if ! validate_delegated_roster "$mode" "${expected_roster[@]}"; then
  record_case "rustfs_child_${mode}" FAIL "MISSING_DELEGATED_CASE" "tests/distributed/run-publication.sh" "delegated child case roster mismatch"
  result_outcome="TEST_FAILURE"
  result_reason="MISSING_DELEGATED_CASE"
  result_exit=1
  printf 'run-publication.sh: delegated child case roster is incomplete or unexpected\n' >&2
  exit 1
fi
append_case_log_text "$child_cases_text" || true
record_case "rustfs_child_${mode}" PASS "" "tests/distributed/run-publication.sh" "delegated real-service runner passed"
case "$mode" in
  integration-smoke)
    echo "D04-I integration smoke passed"
    pass_exit "INTEGRATION_SMOKE_PASSED"
    ;;
  authority-smoke)
    echo "D05-E authority smoke passed"
    pass_exit "AUTHORITY_SMOKE_PASSED"
    ;;
  authority-rpc-smoke)
    echo "D05-E2 Authority RPC smoke passed"
    pass_exit "AUTHORITY_RPC_SMOKE_PASSED"
    ;;
  reader-smoke)
    echo "D05-C reader smoke passed"
    pass_exit "READER_SMOKE_PASSED"
    ;;
  writer-smoke)
    echo "D05-F writer smoke passed"
    pass_exit "WRITER_SMOKE_PASSED"
    ;;
  writer-f2-smoke)
    echo "D05-F2 writer smoke passed"
    pass_exit "WRITER_F2_SMOKE_PASSED"
    ;;
  lifecycle-smoke)
    echo "D05-G lifecycle smoke passed"
    pass_exit "LIFECYCLE_SMOKE_PASSED"
    ;;
  lifecycle-integration-smoke)
    echo "D05-I lifecycle integration smoke passed"
    pass_exit "LIFECYCLE_INTEGRATION_SMOKE_PASSED"
    ;;
  host-smoke)
    echo "D05-G2 host smoke passed"
    pass_exit "HOST_SMOKE_PASSED"
    ;;
  active-smoke)
    echo "D05-H Active smoke passed"
    pass_exit "ACTIVE_SMOKE_PASSED"
    ;;
  activation-evidence-smoke)
    echo "D05-H2 activation evidence smoke passed"
    pass_exit "ACTIVATION_EVIDENCE_SMOKE_PASSED"
    ;;
  *)
    echo "D04-P2/D04-I/D05-C/D05-E/D05-F combined publication, reader and writer acceptance passed"
    echo "D05-G lifecycle RPC acceptance passed"
    echo "D05-G2 host acceptance passed"
    pass_exit "PUBLICATION_ACCEPTANCE_PASSED"
    ;;
esac
