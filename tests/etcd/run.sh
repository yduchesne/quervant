#!/usr/bin/env bash
# Run the real etcd suites in isolated, pinned infrastructure. Cargo owns test results.
set -euo pipefail

main() {
  if [ "$#" -ne 0 ]; then
    printf 'run.sh takes no arguments\n' >&2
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
  python3 tests/etcd/run-suite.py --target catalog_etcd

  echo "== Real etcd coordinator integration tests =="
  python3 tests/etcd/run-suite.py --target control_etcd

  echo "== Real etcd provisioning integration tests =="
  python3 tests/etcd/run-suite.py --target provisioning_etcd

  echo "== Real etcd writer-grant allocation integration tests =="
  python3 tests/etcd/run-suite.py --target grant_etcd

  echo "== Real etcd D05 enrolment integration tests =="
  python3 tests/etcd/run-suite.py --target enrollment_etcd

  echo "== Real etcd D05 applied-ack-loss forwarding test =="
  python3 tests/etcd/run-suite.py --lib \
    --filter control::tests::enrollment_real::enrollment_applied_ack_loss_conflict_and_failover_on_real_etcd

  echo "== Real etcd D05 reserved desired/grant fence test =="
  python3 tests/etcd/run-suite.py --lib \
    --filter control::tests::enrollment_real::enrollment_reserved_desired_and_grant_fences_on_real_etcd

}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
