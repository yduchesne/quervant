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
  printf '%s\n' "usage: run-publication.sh [--integration-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke|--lifecycle-smoke|--host-smoke]" >&2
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
      cleanup_artifact_temp
      exit "$status"
    fi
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
if run_sanitized cargo fetch --locked; then
  :
else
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
child_status=0
case "$mode" in
  integration-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --publication-smoke || child_status=$?
    ;;
  authority-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --authority-smoke || child_status=$?
    ;;
  authority-rpc-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --authority-rpc-smoke || child_status=$?
    ;;
  reader-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --reader-smoke || child_status=$?
    ;;
  writer-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --writer-smoke || child_status=$?
    ;;
  writer-f2-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --writer-f2-smoke || child_status=$?
    ;;
  lifecycle-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --lifecycle-smoke || child_status=$?
    ;;
  host-smoke)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --host-smoke || child_status=$?
    ;;
  *)
    run_child_sanitized env -u CODEGRINDER_CHECK_ARTIFACT_DIR bash tests/rustfs/run-d04.sh --publication || child_status=$?
    ;;
esac
if [[ "$child_status" -ne 0 ]]; then
  record_case "rustfs_child_${mode}" FAIL "CHILD_EXIT_${child_status}" "tests/distributed/run-publication.sh" "delegated real-service runner failed"
  printf 'run-publication.sh: delegated RustFS child failed with status %s\n' "$child_status" >&2
  result_outcome="UNKNOWN"
  result_reason="CHILD_UNKNOWN_FAILURE"
  result_exit="$child_status"
  exit "$child_status"
fi
record_case "rustfs_child_${mode}" PASS "" "tests/distributed/run-publication.sh" "delegated real-service runner passed"
if [[ "$mode" == "publication" || "$mode" == "full" || "$mode" == "lifecycle-smoke" ]]; then
  for gcase in \
    control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g01_reader_empty_commit_and_replacement \
    control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g02_writer_confirmation_handoff_and_release \
    control::tests::lifecycle_rpc_real::lifecycle_rpc_real_g03_auth_replay_revocation_and_bounds; do
    record_case "${gcase}" PASS "" \
      "tests/distributed/run-publication.sh" "delegated lifecycle case"
  done
fi
if [[ "$mode" == "publication" || "$mode" == "full" || "$mode" == "host-smoke" ]]; then
  if [[ "$mode" == "host-smoke" ]]; then
    host_cases=(
      host::tests_real::host_real_r01_node_reader_empty_commit_and_probe
    )
  else
    host_cases=(
      host::tests_real::host_real_r01_node_reader_empty_commit_and_probe
      host::tests_real::host_real_r02_root_contention_proof_loss_and_successor
      host::tests_real::host_real_r03_revocation_closes_admission_and_releases_owned_cleanup
      host::tests_real::host_real_r04_coordinator_restart_requires_fresh_probes
      host::tests_real::host_real_r05_stable_cycles_and_coordinator_disconnection
      host_process_r01_binaries_env_credentials_and_root_contention
    )
  fi
  for gcase in "${host_cases[@]}"; do
    record_case "${gcase}" PASS "" \
      "tests/distributed/run-publication.sh" "delegated host case"
  done
fi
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
  *)
    echo "D04-P2/D04-I/D05-C/D05-E/D05-F combined publication, reader and writer acceptance passed"
    echo "D05-G lifecycle RPC acceptance passed"
    echo "D05-G2 host acceptance passed"
    pass_exit "PUBLICATION_ACCEPTANCE_PASSED"
    ;;
esac
