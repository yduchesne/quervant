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
#   tests/distributed/run-publication.sh --host-smoke
#   tests/distributed/run-publication.sh --active-smoke
#
# The no-argument form is the mandatory combined runner. The optional
# `--integration-smoke` form uses the same owned-service and toolchain setup but
# selects only the D04-I R2 real-boundary case. `--authority-smoke` selects only
# the D05-E R1 publication-service case. `--reader-smoke` selects the D05-C R01,
# R05b and R07-R11 reader cases for incremental feedback.
set -euo pipefail
result_outcome="UNSET"
result_reason="UNSET"
result_exit=0
case_log=""
artifact_dir=""
standalone_artifact_dir=""
child_artifact_arg=""
work=""

record_case() {
  local case_id="$1" status="$2" error_code="${3:-}" source="$4" context="${5:-}"
  [[ -n "$case_log" ]] || return 0
  printf '%s\t%s\t%s\t%s\t%s\n' \
    "$case_id" "$status" "$error_code" "$source" "$context" >> "$case_log"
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
  printf '%s\n' "usage: run-publication.sh [--integration-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke|--lifecycle-smoke|--host-smoke|--active-smoke]" >&2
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
cleanup_artifact_temp() {
  if [[ -n "$case_log" ]]; then
    rm -f -- "$case_log" || true
  fi
  if [[ -n "$standalone_artifact_dir" ]]; then
    rm -rf -- "$standalone_artifact_dir" || true
  fi
}
finish_exit() {
  local status=$?
  trap - EXIT
  set +e
  if [[ -n "$work" ]]; then
    rm -rf -- "$work" || true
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
  local write_status=0
  if [[ -s "$case_log" ]]; then
    python3 tests/qa/run_artifact.py write-result \
      --dir "$artifact_dir" --outcome "$outcome" --exit-code "$exit_code" \
      --reason-code "$reason" --cases "$case_log" || write_status=$?
  else
    python3 tests/qa/run_artifact.py write-result \
      --dir "$artifact_dir" --outcome "$outcome" --exit-code "$exit_code" \
      --reason-code "$reason" || write_status=$?
  fi
  if [[ "$write_status" -ne 0 ]]; then
    printf 'run-publication.sh: failed to write sanitized result artifact\n' >&2
    if [[ "$exit_code" -eq 0 ]]; then
      exit_code=1
    fi
  fi
  cleanup_artifact_temp
  exit "$exit_code"
}
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"
run_sanitized() {
  local -a pipeline_status
  set +e
  "$@" 2>&1 | python3 tests/qa/run_artifact.py filter-output
  pipeline_status=("${PIPESTATUS[@]}")
  set -e
  if [[ "${pipeline_status[1]:-1}" -ne 0 ]]; then
    printf 'run-publication.sh: sanitized output filter failed\n' >&2
    return "${pipeline_status[1]:-1}"
  fi
  return "${pipeline_status[0]:-1}"
}
run_child_sanitized() {
  run_sanitized "$@"
}
if ! case_log="$(umask 077 && mktemp "${TMPDIR:-/tmp}/quervant-publication-cases.XXXXXX")"; then
  printf 'run-publication.sh: could not create private case evidence file\n' >&2
  exit 2
fi
chmod 600 "$case_log" || true
if [[ -n "${CODEGRINDER_CHECK_ARTIFACT_DIR:-}" ]]; then
  artifact_dir="${CODEGRINDER_CHECK_ARTIFACT_DIR}"
  if ! python3 tests/qa/run_artifact.py validate-dir "$artifact_dir"; then
    rm -f -- "$case_log" || true
    printf 'run-publication.sh: CODEGRINDER_CHECK_ARTIFACT_DIR is not an owned private directory\n' >&2
    exit 2
  fi
else
  if ! standalone_artifact_dir="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-publication-artifact.XXXXXX")"; then
    rm -f -- "$case_log" || true
    printf 'run-publication.sh: could not create private standalone artifact directory\n' >&2
    exit 2
  fi
  chmod 700 "$standalone_artifact_dir"
  artifact_dir="$standalone_artifact_dir"
fi
trap finish_exit EXIT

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
    --host-smoke) mode="host-smoke" ;;
    --active-smoke) mode="active-smoke" ;;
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

tmp_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
work="$(mktemp -d "$tmp_root/quervant-publication.XXXXXX")"
# historical cleanup contract: trap 'rm -rf -- "$work"' EXIT (finish_exit removes it too)

mkdir "$work/fixture"
echo "== install pinned etcd fixture =="
if ! install_out="$(bash tests/etcd/install-fixture.sh "$work/fixture" 2>&1)"; then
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
[ "$("$PROTOC" --version)" = "libprotoc 31.1" ] || {
  RESULT_REASON=PROTOC_VERSION env_fail "unexpected protoc version"
}

export QUERVANT_D02_ETCD_BIN="$etcd_bin"
export QUERVANT_D02_ETCDCTL_BIN="$etcdctl_bin"
export QUERVANT_D02_REAL_ETCD=1
export QUERVANT_D03_REAL_ETCD=1
export CARGO_TERM_COLOR=never
# The combined target's orchestration future needs an explicit bounded stack.
export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"

echo "== etcd version =="
run_sanitized "$etcd_bin" --version || {
  RESULT_REASON=ETCD_VERSION_FAILED env_fail "etcd version command failed"
}

echo "== D04-P2/D04-I publication initialization (owned etcd + RustFS) =="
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
  host_process_r01_binaries_env_credentials_and_root_contention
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
readonly -a DELEGATED_ACTIVE_CASES=(
  active_real_owner_transfer_publication_and_history
  control::tests::publication_g2_real::active_real_publication_recovery_barrier
  local::reader_real::active_real_reader_writer_observation
)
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
  host-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --host-smoke --artifact-dir "$child_aux" || child_status=$?
    ;;
  active-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --active-smoke --artifact-dir "$child_aux" || child_status=$?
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
child_cases_ok=1
child_cases_text=""
if [[ -f "$child_aux/cases.json" ]]; then
  if child_cases_text="$(python3 tests/qa/run_artifact.py emit-cases --dir "$child_aux")"; then
    :
  else
    child_cases_ok=0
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
  if [[ "$child_cases_ok" -eq 1 ]]; then
    printf '%s\n' "$child_cases_text" >> "$case_log"
  fi
  record_case "rustfs_child_${mode}" FAIL "CHILD_EXIT_${child_status}" "tests/distributed/run-publication.sh" "delegated real-service runner failed"
  printf 'run-publication.sh: delegated RustFS child failed with status %s\n' "$child_status" >&2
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
if [[ "$child_cases_ok" -ne 1 || "$child_result_valid" -ne 1 || "$child_outcome" != "PASS" || "$child_exit" != "0" || -z "$child_reason" ]]; then
  record_case "rustfs_child_${mode}" FAIL "CHILD_RESULT_INVALID" "tests/distributed/run-publication.sh" "delegated result artifact invalid"
  result_outcome="TEST_FAILURE"
  result_reason="CHILD_RESULT_INVALID"
  result_exit=1
  printf 'run-publication.sh: delegated RustFS child result artifact is missing or invalid\n' >&2
  exit 1
fi
if [[ "$child_cases_ok" -eq 1 ]]; then
  printf '%s\n' "$child_cases_text" >> "$case_log"
fi
verify_delegated_case() {
  local expected="$1"
  local count passed
  count="$(printf '%s\n' "$child_cases_text" | awk -F '\t' -v id="$expected" '$1 == id {n += 1} END {print n + 0}')"
  passed="$(printf '%s\n' "$child_cases_text" | awk -F '\t' -v id="$expected" '$1 == id && $2 == "PASS" {n += 1} END {print n + 0}')"
  if [[ "$count" != "1" || "$passed" != "1" ]]; then
    record_case "rustfs_child_${mode}" FAIL "MISSING_DELEGATED_CASE" "tests/distributed/run-publication.sh" "delegated case inventory mismatch"
    result_outcome="TEST_FAILURE"
    result_reason="MISSING_DELEGATED_CASE"
    result_exit=1
    printf 'run-publication.sh: delegated child is missing, duplicating or failing mandatory case\n' >&2
    exit 1
  fi
}
if [[ "$mode" == "publication" || "$mode" == "full" || "$mode" == "lifecycle-smoke" ]]; then
  for expected in "${DELEGATED_LIFECYCLE_CASES[@]}"; do
    verify_delegated_case "$expected"
  done
fi
if [[ "$mode" == "publication" || "$mode" == "full" ]]; then
  for expected in "${DELEGATED_HOST_CASES[@]}"; do
    verify_delegated_case "$expected"
  done
elif [[ "$mode" == "host-smoke" ]]; then
  for expected in "${DELEGATED_HOST_SMOKE_CASES[@]}"; do
    verify_delegated_case "$expected"
  done
fi
if [[ "$mode" == "publication" || "$mode" == "full" || "$mode" == "active-smoke" ]]; then
  for expected in "${DELEGATED_ACTIVE_CASES[@]}"; do
    verify_delegated_case "$expected"
  done
fi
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
  host-smoke)
    echo "D05-G2 host smoke passed"
    pass_exit "HOST_SMOKE_PASSED"
    ;;
  active-smoke)
    echo "D05-H Active smoke passed"
    pass_exit "ACTIVE_SMOKE_PASSED"
    ;;
  *)
    echo "D04-P2/D04-I/D05-C/D05-E/D05-F combined publication, reader and writer acceptance passed"
    echo "D05-G lifecycle RPC acceptance passed"
    echo "D05-G2 host acceptance passed"
    pass_exit "PUBLICATION_ACCEPTANCE_PASSED"
    ;;
esac
