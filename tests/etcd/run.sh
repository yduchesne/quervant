#!/usr/bin/env bash
# Authoritative local/hosted entry for the D02 real-etcd acceptance suite.
#
# Installs the pinned etcd binary into an owned temporary directory, exports the
# fixture environment, runs exactly the ten real catalog parent tests serially,
# and then *independently* validates the recorded roster of owned child runs.
#
# Sourcing this file defines `validate_log` and `main` only (plus shell flags);
# normal invocation runs `main`.
set -euo pipefail

# Fail-closed validation of the actual libtest log: the exact ten parents, the
# exact 25 owned child ready/reap runs, correct restart identity, and one clean
# summary. Prints a fixed pass marker only when every check holds.
validate_log() {
  python3 - "$1" <<'PY'
import re
import sys
from collections import Counter
from pathlib import Path

names = {
    "R01": "d02_r01_explicit_bootstrap_is_atomic_and_open_is_read_only",
    "R02": "d02_r02_catalog_lifecycle_routing_schema_history_and_names",
    "R03": "d02_r03_concurrent_create_never_duplicates_name_or_id",
    "R04": "d02_r04_conflicting_entry_mutations_and_name_reservations",
    "R05": "d02_r05_receipts_replay_exactly_and_detect_changed_commands",
    "R06": "d02_r06_pinned_pages_compaction_and_corruption_fail_closed",
    "R07": "d02_r07_actual_mtls_rbac_and_wrong_identity_rejection",
    "R08": "d02_r08_abrupt_restart_preserves_catalog_and_replay",
    "R09": "d02_r09_orphans_and_foreign_etcd_cannot_be_bootstrapped_over",
    "R10": "d02_r10_unavailable_backend_never_returns_cached_success",
}
expected_runs = {case: {(1, 1)} for case in names}
expected_runs["R05"] = {(1, 1), (2, 1)}
expected_runs["R06"] = {(i, 1) for i in range(1, 11)}
expected_runs["R08"] = {(1, 1), (1, 2)}
expected_runs["R09"] = {(i, 1) for i in range(1, 5)}
expected_runs["R10"] = {(1, 1), (1, 2)}
expected = {(c, f, r) for c, fr in expected_runs.items() for f, r in fr}


def require(condition, reason):
    if not condition:
        raise SystemExit("D02_REAL_ETCD_GATE_FAIL " + reason)


require(len(expected) == 25, "ROSTER_CONSTANT")

ready = {}
reaped = set()
passed = set()
registered = Counter()
summary_count = 0
running_count = 0
active = None
by_name = {name: case for case, name in names.items()}
ready_re = re.compile(
    r"D02_CHILD_READY case=(R\d\d) fixture=(\d+) run=(\d+) "
    r"pid=(\d+) native=(\d+) port=(\d+) version=3\.6\.17"
)
reap_re = re.compile(
    r"D02_CHILD_REAP case=(R\d\d) fixture=(\d+) run=(\d+) pid=(\d+) native=(\d+)"
)
pass_re = re.compile(r"D02_REAL_PASS case=(R\d\d)")
summary_re = re.compile(
    r"test result: ok\. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;.*"
)

with Path(sys.argv[1]).open(encoding="utf-8", errors="replace") as stream:
    for raw in stream:
        line = raw.strip()
        if line.startswith("running ") and line.endswith(" tests"):
            require(line == "running 10 tests", "BAD_TEST_COUNT")
            running_count += 1
        match = re.match(r"^test (d02_r\d\d_\w+) \.\.\.", line)
        if line.startswith("test ") and not line.startswith("test result:"):
            require(match is not None, "UNEXPECTED_TEST")
        if match:
            name = match.group(1)
            require(name in by_name, "UNEXPECTED_TEST")
            require(active is None, "OVERLAPPING_OR_MISSING_PARENT_PASS")
            registered[name] += 1
            require(registered[name] == 1, "DUPLICATE_PARENT")
            active = by_name[name]
        if line.startswith("D02_CHILD_READY"):
            m = ready_re.fullmatch(line)
            require(m is not None, "MALFORMED_READY")
            case, f, r, pid, native, port = m.groups()
            key = (case, int(f), int(r))
            pid, native, port = int(pid), int(native), int(port)
            require(case == active and case not in passed, "UNEXPECTED_READY_CASE")
            require(key in expected and key not in ready, "UNEXPECTED_READY_RUN")
            require(pid > 0 and native > 0 and 1 <= port <= 65535, "INVALID_READY_IDENTITY")
            if int(r) == 2:
                prev = (case, int(f), 1)
                require(prev in reaped, "RESTART_BEFORE_REAP")
                require(
                    ready[prev][0] != pid and ready[prev][1:] == (native, port),
                    "RESTART_IDENTITY_MISMATCH",
                )
            ready[key] = (pid, native, port)
        elif line.startswith("D02_CHILD_REAP"):
            m = reap_re.fullmatch(line)
            require(m is not None, "MALFORMED_REAP")
            case, f, r, pid, native = m.groups()
            key = (case, int(f), int(r))
            require(case == active and key in ready and key not in reaped, "UNEXPECTED_REAP")
            require(ready[key][:2] == (int(pid), int(native)), "REAP_IDENTITY_MISMATCH")
            reaped.add(key)
        elif line.startswith("D02_REAL_PASS"):
            m = pass_re.fullmatch(line)
            require(m is not None, "MALFORMED_PARENT_PASS")
            case = m.group(1)
            require(case == active and case not in passed, "UNEXPECTED_PARENT_PASS")
            require(
                {(case, f, r) for f, r in expected_runs[case]} <= reaped,
                "MISSING_CHILD_REAP",
            )
            passed.add(case)
            active = None
        if line.startswith("test result:"):
            require(summary_re.fullmatch(line) is not None, "BAD_LIBTEST_SUMMARY")
            summary_count += 1

require(running_count == 1 and summary_count == 1, "MISSING_OR_DUPLICATE_SUMMARY")
require(
    registered == Counter(names.values()) and passed == set(names) and active is None,
    "INCOMPLETE_PARENT_ROSTER",
)
require(set(ready) == reaped == expected, "INCOMPLETE_CHILD_ROSTER")
print("D02_REAL_ETCD_GATE_PASS parents=10 children=25")
PY
}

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

  local tmp_root work
  tmp_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
  work="$(mktemp -d "$tmp_root/quervant-d02-etcd.XXXXXX")"
  # shellcheck disable=SC2064
  trap "rm -rf '$work'" EXIT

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

  echo "== D02 real catalog acceptance (10 parents / 25 child runs) =="
  cargo test --locked -p quervant-distributed --test catalog_etcd \
    -- --ignored --test-threads=1 --nocapture --color never 2>&1 \
    | tee "$work/real-run.log"

  # Unconditional independent roster validation (never a substitute for the
  # Cargo exit status above, which `pipefail` already enforces).
  validate_log "$work/real-run.log"

  export QUERVANT_D03_REAL_ETCD=1
  echo "== D03 real coordinator acceptance (6 parents / 20 member runs) =="
  cargo test --locked -p quervant-distributed --test control_etcd \
    -- --ignored --test-threads=1 --nocapture --color never 2>&1 \
    | tee "$work/control-run.log"
  python3 tests/etcd/validate-control-log.py "$work/control-run.log"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
