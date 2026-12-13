#!/usr/bin/env bash
# Run the real etcd suites in isolated, pinned infrastructure. Cargo owns test results.
set -euo pipefail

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

# Execute one exact discovered D05 case once and fail closed when the ordinary
# libtest summary does not report exactly one passed and zero failed tests.
run_d05_exact() {
  local label="$1" spool="$2"
  shift 2
  local status=0 passed failed
  cargo test --locked -p quervant-distributed "$@" \
    -- --ignored --exact --test-threads=1 > "$spool" 2>&1 || status=$?
  cat "$spool"
  if [ "$status" -ne 0 ]; then
    printf 'run.sh: %s failed with status %s\n' "$label" "$status" >&2
    return "$status"
  fi
  passed="$(sed -n 's/^test result: ok\. \([0-9][0-9]*\) passed; \([0-9][0-9]*\) failed;.*/\1/p' "$spool" | tail -n 1)"
  failed="$(sed -n 's/^test result: ok\. [0-9][0-9]* passed; \([0-9][0-9]*\) failed;.*/\1/p' "$spool" | tail -n 1)"
  if [ "$passed" != 1 ] || [ "$failed" != 0 ]; then
    printf 'run.sh: %s executed %s passed / %s failed; expected exactly 1 passed and 0 failed\n' \
      "$label" "${passed:-0}" "${failed:-0}" >&2
    return 1
  fi
}

main() {
  local mode=full
  case "${1:-}" in
    "") ;;
    --enrollment-smoke) mode=smoke ;;
    *)
      printf 'usage: run.sh [--enrollment-smoke]\n' >&2
      return 2
      ;;
  esac
  if [ "$#" -gt 1 ]; then
    printf 'usage: run.sh [--enrollment-smoke]\n' >&2
    return 2
  fi

  local repo_root
  repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
  cd "$repo_root"

  # Exact pinned compiler/toolchain.
  case "$(rustc --version)" in
    "rustc 1.98.1 "*) ;;
    *) echo "run.sh: rustc must be 1.98.1" >&2; return 1 ;;
  esac
  case "$(cargo --version)" in
    "cargo 1.98.1 "*) ;;
    *) echo "run.sh: cargo must be 1.98.1" >&2; return 1 ;;
  esac

  local tmp_root
  # The EXIT trap runs after main returns; retain the owned path in shell scope.
  tmp_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
  work="$(mktemp -d "$tmp_root/quervant-etcd.XXXXXX")"
  # Trap captures only the owned temporary directory, including paths with spaces.
  trap 'rm -rf -- "$work"' EXIT

  mkdir "$work/fixture"
  echo "== install pinned etcd fixture =="
  local install_out etcd_bin etcdctl_bin
  install_out="$(bash tests/etcd/install-fixture.sh "$work/fixture")"
  printf '%s\n' "$install_out"
  etcd_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcd_bin=//p')"
  etcdctl_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcdctl_bin=//p')"
  [ -n "$etcd_bin" ] || { echo "run.sh: missing etcd_bin" >&2; return 1; }
  [ -n "$etcdctl_bin" ] || { echo "run.sh: missing etcdctl_bin" >&2; return 1; }

  echo "== resolve pinned vendored protoc =="
  cargo fetch --locked
  local expected_protoc
  expected_protoc="$(python3 tests/etcd/protoc-path.py)"
  if [ -n "${PROTOC:-}" ]; then
    if [ "$(realpath "$PROTOC")" != "$(realpath "$expected_protoc")" ]; then
      echo "run.sh: ambient PROTOC is not the pinned vendored binary" >&2
      return 1
    fi
  fi
  export PROTOC="$expected_protoc"
  [ "$("$PROTOC" --version)" = "libprotoc 31.1" ] \
    || { echo "run.sh: unexpected protoc version" >&2; return 1; }

  export QUERVANT_D02_ETCD_BIN="$etcd_bin"
  export QUERVANT_D02_ETCDCTL_BIN="$etcdctl_bin"
  export QUERVANT_D02_REAL_ETCD=1
  export CARGO_TERM_COLOR=never

  echo "== etcd version =="
  "$etcd_bin" --version

  export QUERVANT_D03_REAL_ETCD=1
  echo "== Real etcd catalog integration tests =="
  cargo test --locked -p quervant-distributed --test catalog_etcd \
    -- --ignored --test-threads=1

  # D05-D: discover the ignored reader-report case from the same target before
  # the broad serial control suite executes it. Ordinary (non-ignored) listing
  # entries are not an execution proof and must not satisfy this selection.
  echo "== Discover D05-D real reader-report case =="
  local control_listing control_cases control_count
  control_listing="$(cargo test --locked -p quervant-distributed --test control_etcd \
    -- --list --ignored)" \
    || { echo "run.sh: D05-D control case discovery failed" >&2; return 1; }
  control_cases="$(printf '%s\n' "$control_listing" \
    | sed -n 's/^\(.*reader_report_real_etcd_tag4_replay_stale_and_lease_loss\): test$/\1/p')"
  control_count="$(printf '%s\n' "$control_cases" | sed '/^$/d' | wc -l | tr -d ' ')"
  if [ "$control_count" -ne 1 ]; then
    printf 'run.sh: expected exactly one ignored D05-D control case, found %s\n' \
      "$control_count" >&2
    return 1
  fi
  printf '%s\n' "$control_cases"

  echo "== Real etcd coordinator integration tests =="
  cargo test --locked -p quervant-distributed --test control_etcd \
    -- --ignored --test-threads=1

  echo "== Real etcd provisioning integration tests =="
  cargo test --locked -p quervant-distributed --test provisioning_etcd \
    -- --ignored --test-threads=1

  echo "== Real etcd writer-grant allocation integration tests =="
  cargo test --locked -p quervant-distributed --test grant_etcd \
    -- --ignored --test-threads=1

  # D05: fail-closed discovery of every ignored enrolment_real_* case in both
  # the integration target and the in-crate real fault target before serial
  # execution. Either missing/zero discovery result is a hard failure.
  echo "== Discover D05 enrolment integration cases =="
  local enrollment_listing enrollment_cases case_name duplicates
  enrollment_listing="$(cargo test --locked -p quervant-distributed \
    --test enrollment_etcd -- --list --ignored)" \
    || { echo "run.sh: enrolment case discovery failed" >&2; return 1; }
  enrollment_cases="$(printf '%s\n' "$enrollment_listing" \
    | sed -n 's/^\(.*enrollment_real_[A-Za-z0-9_]*\): test$/\1/p')"
  [ -n "$enrollment_cases" ] \
    || { echo "run.sh: no ignored enrollment_real_* case discovered" >&2; return 1; }
  duplicates="$(printf '%s\n' "$enrollment_cases" | sort | uniq -d)"
  [ -z "$duplicates" ] \
    || { printf 'run.sh: duplicate discovered D05 cases: %s\n' "$duplicates" >&2; return 1; }
  printf '%s\n' "$enrollment_cases"

  echo "== Discover D05 in-crate real fault cases =="
  local lib_listing lib_cases
  lib_listing="$(cargo test --locked -p quervant-distributed \
    --lib -- --list --ignored)" \
    || { echo "run.sh: in-crate enrolment case discovery failed" >&2; return 1; }
  lib_cases="$(printf '%s\n' "$lib_listing" \
    | sed -n 's/^\(.*enrollment_real_[A-Za-z0-9_]*\): test$/\1/p')"
  [ -n "$lib_cases" ] \
    || { echo "run.sh: no ignored in-crate enrollment_real_* case discovered" >&2; return 1; }
  duplicates="$(printf '%s\n' "$lib_cases" | sort | uniq -d)"
  [ -z "$duplicates" ] \
    || { printf 'run.sh: duplicate discovered in-crate D05 cases: %s\n' "$duplicates" >&2; return 1; }
  printf '%s\n' "$lib_cases"

  if [ "$mode" = smoke ]; then
    case_name="$(select_d05_case "$enrollment_cases" \
      enrollment_real_etcd_durable_binding_rbac_and_denial "smoke case")" \
      || return 1
    echo "== D05 enrolment smoke: $case_name =="
    run_d05_exact "smoke $case_name" "$work/d05-smoke-integration.log" \
      --test enrollment_etcd "$case_name" || return $?
    case_name="$(select_d05_case "$lib_cases" \
      enrollment_real_lost_acknowledgment_fenced_conflicts_and_no_resubmit \
      "in-crate smoke case")" || return 1
    echo "== D05 enrolment fault smoke: $case_name =="
    run_d05_exact "in-crate smoke $case_name" "$work/d05-smoke-lib.log" \
      --lib "$case_name" || return $?
    return 0
  fi

  echo "== Real etcd D05 enrolment integration tests =="
  local exact_index=0
  while IFS= read -r case_name; do
    [ -n "$case_name" ] || continue
    exact_index=$((exact_index + 1))
    run_d05_exact "integration $case_name" "$work/d05-integration-$exact_index.log" \
      --test enrollment_etcd "$case_name" || return $?
  done <<< "$enrollment_cases"

  echo "== Real etcd D05 in-crate enrolment fault tests =="
  exact_index=0
  while IFS= read -r case_name; do
    [ -n "$case_name" ] || continue
    exact_index=$((exact_index + 1))
    run_d05_exact "in-crate $case_name" "$work/d05-lib-$exact_index.log" \
      --lib "$case_name" || return $?
  done <<< "$lib_cases"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
