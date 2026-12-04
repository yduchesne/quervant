#!/usr/bin/env bash
set -euo pipefail

: "${PERF07H_SERVICE_MODE:?export construction or terminal}"
: "${PERF07H_EXPECTED_HEAD:?export the full qualifying commit SHA}"
: "${PERF07H_EVIDENCE:?export an absolute evidence directory}"
case "$PERF07H_SERVICE_MODE" in
  construction|terminal) ;;
  *) echo 'PERF07_H_BLOCKED: invalid service mode' >&2; exit 2 ;;
esac
case "$PERF07H_EVIDENCE" in
  /*) ;;
  *) echo 'PERF07_H_BLOCKED: evidence directory must be absolute' >&2; exit 2 ;;
esac
if [[ ! "$PERF07H_EXPECTED_HEAD" =~ ^[0-9a-f]{40}$ ]]; then
  echo 'PERF07_H_BLOCKED: expected head must be a full lowercase commit SHA' >&2
  exit 2
fi
mkdir -p -- "$PERF07H_EVIDENCE"
PERF07H_SESSION="$(mktemp -d "${PERF07H_EVIDENCE}/rustfs-${PERF07H_SERVICE_MODE}-$(date -u +%Y%m%dT%H%M%SZ)-XXXXXX")"
PERF07H_RUNTIME=''
PERF07H_CONTAINER_ID=''
PERF07H_CREATE_ATTEMPTED=0
PERF07H_LOGGING_FAILED=0
PERF07H_IMAGE='rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c'
PERF07H_RUN="$(date +%s)-$$"
PERF07H_CONTAINER="quervant-perf07h-${PERF07H_RUN}"

# A label is used once per session. Keep the exact argv separately from raw
# output; none of the commands passed here contains credential values.
perf07h_log() {
  local label="$1"
  shift
  local -a statuses
  local timing_failed=0
  if test -e "$PERF07H_SESSION/$label.log" ||
     test -e "$PERF07H_SESSION/$label.exit" ||
     test -e "$PERF07H_SESSION/$label.command"; then
    echo "PERF07_H_BLOCKED: evidence label already exists: $label" >&2
    PERF07H_LOGGING_FAILED=1
    return 2
  fi
  printf '%q ' "$@" > "$PERF07H_SESSION/$label.command" || { PERF07H_LOGGING_FAILED=1; return 2; }
  printf '\n' >> "$PERF07H_SESSION/$label.command" || { PERF07H_LOGGING_FAILED=1; return 2; }
  date -u +'%Y-%m-%dT%H:%M:%SZ' > "$PERF07H_SESSION/$label.start" || {
    PERF07H_LOGGING_FAILED=1
    return 2
  }
  if "$@" 2>&1 | tee "$PERF07H_SESSION/$label.log"; then
    statuses=("${PIPESTATUS[@]}")
  else
    statuses=("${PIPESTATUS[@]}")
  fi
  printf 'command_exit=%s\ntee_exit=%s\n' "${statuses[0]}" "${statuses[1]}" \
    > "$PERF07H_SESSION/$label.exit" || { PERF07H_LOGGING_FAILED=1; return 2; }
  if ! date -u +'%Y-%m-%dT%H:%M:%SZ' > "$PERF07H_SESSION/$label.end"; then
    PERF07H_LOGGING_FAILED=1
    timing_failed=1
  fi
  if test "${statuses[1]}" -ne 0; then PERF07H_LOGGING_FAILED=1; fi
  if test "${statuses[0]}" -ne 0; then return "${statuses[0]}"; fi
  if test "${statuses[1]}" -ne 0; then return 2; fi
  if test "$timing_failed" -ne 0; then return 2; fi
}

perf07h_source_check() {
  local label="$1"
  perf07h_log "$label" python3 - "$PERF07H_EXPECTED_HEAD" <<'PY'
import subprocess
import sys

expected = sys.argv[1]
head = subprocess.check_output(['git', 'rev-parse', '--verify', 'HEAD'], text=True).strip()
tree = subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], text=True).strip()
print(f'expected_head={expected}\nactual_head={head}\nactual_tree={tree}', flush=True)
if head != expected:
    raise SystemExit('PERF07_H_BLOCKED: HEAD changed or does not match the qualified candidate')
for argv in (
    ['git', 'diff', '--quiet', '--'],
    ['git', 'diff', '--cached', '--quiet', '--'],
):
    result = subprocess.run(argv, check=False)
    print(f'{argv!r} exit={result.returncode}', flush=True)
    if result.returncode != 0:
        raise SystemExit('PERF07_H_BLOCKED: tracked source/index changed during qualification')
PY
}

perf07h_gate() {
  local label="$1"
  shift
  local result=0
  perf07h_source_check "source-before-$label" || return $?
  if perf07h_log "$label" "$@"; then :; else result=$?; fi
  if perf07h_source_check "source-after-$label"; then :; else
    if test "$result" -eq 0; then result=2; fi
  fi
  return "$result"
}

perf07h_cleanup() {
  local result=$?
  local cleanup_failed=0
  local runtime_ok=0
  local listing_ok=0
  local -a listing_statuses
  trap - EXIT
  if test "$PERF07H_CREATE_ATTEMPTED" -eq 1 && test -z "$PERF07H_CONTAINER_ID"; then
    echo 'PERF07_H_BLOCKED: create was attempted without an exact returned ID; cleanup ownership is unresolved' >&2
    cleanup_failed=1
  fi
  if test -n "$PERF07H_CONTAINER_ID"; then
    if perf07h_log cleanup-remove "$PERF07H_RUNTIME" rm --force --volumes "$PERF07H_CONTAINER_ID"; then
      :
    else
      cleanup_failed=1
    fi
    # A failed inspect is not evidence of absence. Require a responsive runtime
    # and a successful full-ID listing after removal, then check that exact ID.
    if "$PERF07H_RUNTIME" info > /dev/null 2> "$PERF07H_SESSION/cleanup-runtime-info.log"; then
      printf 'command_exit=0\n' > "$PERF07H_SESSION/cleanup-runtime-info.exit"
      runtime_ok=1
    else
      printf 'command_exit=%s\n' "$?" > "$PERF07H_SESSION/cleanup-runtime-info.exit"
      cleanup_failed=1
    fi
    # Keep stderr separate: a successful runtime may emit a warning, which is
    # evidence to retain but is not one of the returned container IDs.
    printf '%q ps --all --no-trunc --quiet\n' "$PERF07H_RUNTIME" \
      > "$PERF07H_SESSION/cleanup-container-list.command"
    if "$PERF07H_RUNTIME" ps --all --no-trunc --quiet \
        2> "$PERF07H_SESSION/cleanup-container-list.stderr" | \
        tee "$PERF07H_SESSION/cleanup-container-list.stdout"; then
      listing_statuses=("${PIPESTATUS[@]}")
    else
      listing_statuses=("${PIPESTATUS[@]}")
    fi
    printf 'command_exit=%s\ntee_exit=%s\n' "${listing_statuses[0]}" "${listing_statuses[1]}" \
      > "$PERF07H_SESSION/cleanup-container-list.exit"
    if test "${listing_statuses[0]}" -eq 0 && test "${listing_statuses[1]}" -eq 0; then
      listing_ok=1
    else
      cleanup_failed=1
    fi
    if test "$runtime_ok" -eq 1 && test "$listing_ok" -eq 1; then
      if perf07h_log cleanup-prove-absence python3 - "$PERF07H_CONTAINER_ID" \
          "$PERF07H_SESSION/cleanup-container-list.stdout" <<'PY'
from pathlib import Path
import re
import sys

container_id = sys.argv[1]
ids = [line.strip() for line in Path(sys.argv[2]).read_text().splitlines() if line.strip()]
if any(re.fullmatch(r'[0-9a-f]{64}', item) is None for item in ids):
    raise SystemExit('PERF07_H_BLOCKED: container listing did not contain only full IDs')
if container_id in ids:
    raise SystemExit('PERF07_H_BLOCKED: exact task container still exists')
print(f'exact_container_absent={container_id}')
PY
      then
        :
      else
        cleanup_failed=1
      fi
    fi
  fi
  if perf07h_source_check source-at-session-exit; then :; else cleanup_failed=1; fi
  if test "$PERF07H_LOGGING_FAILED" -ne 0; then cleanup_failed=1; fi
  if test "$cleanup_failed" -ne 0; then
    echo 'PERF07_H_BLOCKED: source identity or task cleanup remains unresolved' >&2
    if test "$result" -eq 0; then result=2; fi
  fi
  printf 'session_exit=%s\ncleanup_failed=%s\n' "$result" "$cleanup_failed" \
    > "$PERF07H_SESSION/session.exit" || result=2
  printf 'PERF07H_SERVICE_SESSION mode=%s evidence=%s exit=%s\n' \
    "$PERF07H_SERVICE_MODE" "$PERF07H_SESSION" "$result"
  exit "$result"
}
trap perf07h_cleanup EXIT

perf07h_source_check source-before-service
perf07h_log stable-rustc rustc +1.98.1 --version --verbose
perf07h_log stable-cargo cargo +1.98.1 --version

# Runtime information is used only as an availability check. Suppress its
# configuration output and retain the status/error, without environment dumps.
if command -v podman >/dev/null 2>&1; then
  if podman info >/dev/null 2> "$PERF07H_SESSION/podman-info.log"; then
    printf 'command_exit=0\n' > "$PERF07H_SESSION/podman-info.exit"
    PERF07H_RUNTIME=podman
  else
    printf 'command_exit=%s\n' "$?" > "$PERF07H_SESSION/podman-info.exit"
  fi
fi
if test -z "$PERF07H_RUNTIME" && command -v docker >/dev/null 2>&1; then
  if docker info >/dev/null 2> "$PERF07H_SESSION/docker-info.log"; then
    printf 'command_exit=0\n' > "$PERF07H_SESSION/docker-info.exit"
    PERF07H_RUNTIME=docker
  else
    printf 'command_exit=%s\n' "$?" > "$PERF07H_SESSION/docker-info.exit"
  fi
fi
if test -z "$PERF07H_RUNTIME"; then
  echo 'PERF07_H_BLOCKED: no working container runtime' >&2
  exit 2
fi

perf07h_log port-check python3 - "$PERF07H_SESSION/selected-port.txt" <<'PY'
from pathlib import Path
import socket
import sys

for port in (19007, 19017, 19027):
    try:
        with socket.socket() as probe:
            probe.bind(('127.0.0.1', port))
    except OSError as error:
        print(f'port={port} unavailable={error}', flush=True)
        continue
    Path(sys.argv[1]).write_text(str(port))
    print(f'selected_loopback_port={port}', flush=True)
    break
else:
    raise SystemExit('PERF07_H_BLOCKED: all three authorized ports unavailable')
PY
PERF07H_PORT="$(cat "$PERF07H_SESSION/selected-port.txt")"
case "$PERF07H_PORT" in
  19007|19017|19027) ;;
  *) echo 'PERF07_H_BLOCKED: invalid selected port' >&2; exit 2 ;;
esac

# Capture stdout separately: it is the exact container ID, never inferred from
# a name or an arbitrary last line. Credential-bearing argv is not logged.
PERF07H_CREATE_STATUS=0
PERF07H_CREATE_ATTEMPTED=1
if "$PERF07H_RUNTIME" create \
    --name "$PERF07H_CONTAINER" \
    --publish "127.0.0.1:${PERF07H_PORT}:9000" \
    --env RUSTFS_ACCESS_KEY=quervanttest \
    --env RUSTFS_SECRET_KEY=quervantsecret \
    "$PERF07H_IMAGE" \
    > "$PERF07H_SESSION/create.stdout" 2> "$PERF07H_SESSION/create.stderr"; then
  :
else
  PERF07H_CREATE_STATUS=$?
fi
printf 'command_exit=%s\n' "$PERF07H_CREATE_STATUS" > "$PERF07H_SESSION/create.exit"
PERF07H_CREATED_ID="$(cat "$PERF07H_SESSION/create.stdout")"
if [[ "$PERF07H_CREATED_ID" =~ ^[0-9a-f]{64}$ ]]; then
  PERF07H_CONTAINER_ID="$PERF07H_CREATED_ID"
fi
if test "$PERF07H_CREATE_STATUS" -ne 0; then
  cat "$PERF07H_SESSION/create.stderr" >&2
  exit "$PERF07H_CREATE_STATUS"
fi
if test -z "$PERF07H_CONTAINER_ID"; then
  echo 'PERF07_H_BLOCKED: create did not return an exact full container ID; preserve evidence' >&2
  exit 2
fi
perf07h_log start "$PERF07H_RUNTIME" start "$PERF07H_CONTAINER_ID"
perf07h_log identity "$PERF07H_RUNTIME" inspect --format '{{.Id}} {{.Image}}' "$PERF07H_CONTAINER_ID"

PERF07H_HEALTHY=0
for PERF07H_PROBE in $(seq 1 30); do
  if perf07h_log "health-$PERF07H_PROBE" curl --fail --silent --show-error --max-time 5 \
      "http://127.0.0.1:${PERF07H_PORT}/health"; then
    PERF07H_HEALTHY=1
    break
  fi
  if test "$PERF07H_LOGGING_FAILED" -ne 0; then
    echo 'PERF07_H_BLOCKED: health evidence could not be recorded faithfully' >&2
    exit 2
  fi
  sleep 1
done
if test "$PERF07H_HEALTHY" -ne 1; then
  echo 'PERF07_H_BLOCKED: pinned RustFS did not become healthy within 30 probes' >&2
  exit 2
fi

export QUERVANT_RUSTFS_ENDPOINT="http://127.0.0.1:${PERF07H_PORT}"
export QUERVANT_RUSTFS_REGION=us-east-1
export QUERVANT_RUSTFS_BUCKET="quervant-perf07h-${PERF07H_RUN}"
export QUERVANT_RUSTFS_ACCESS_KEY=quervanttest
export QUERVANT_RUSTFS_SECRET_KEY=quervantsecret
printf 'runtime=%s\nrequested_image=%s\ncontainer_id=%s\nendpoint=%s\nregion=%s\nbucket=%s\nhealth_probe=%s\n' \
  "$PERF07H_RUNTIME" "$PERF07H_IMAGE" "$PERF07H_CONTAINER_ID" \
  "$QUERVANT_RUSTFS_ENDPOINT" "$QUERVANT_RUSTFS_REGION" "$QUERVANT_RUSTFS_BUCKET" \
  "$PERF07H_PROBE" > "$PERF07H_SESSION/topology.txt"
cat "$PERF07H_SESSION/topology.txt"

case "$PERF07H_SERVICE_MODE" in
  construction)
    perf07h_gate focused-rf01 cargo +1.98.1 test -p quervant-core --all-features \
      --test pr15g_b_rustfs perf07h_rf01_real_rustfs_sort_bound_lifecycle \
      -- --ignored --exact --nocapture --test-threads=1
    ;;
  terminal)
    # Independent groups all run once. Preserve failures; do not retry.
    PERF07H_TERMINAL_EXIT=0
    if perf07h_gate T04 cargo +1.98.1 test -p quervant-core --all-features \
        --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1; then
      :
    else
      PERF07H_TERMINAL_EXIT=$?
    fi
    if perf07h_gate T05 cargo +1.98.1 test -p quervant-core --all-features \
        --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1; then
      :
    else
      PERF07H_GATE_EXIT=$?
      if test "$PERF07H_TERMINAL_EXIT" -eq 0; then
        PERF07H_TERMINAL_EXIT=$PERF07H_GATE_EXIT
      fi
    fi
    if perf07h_gate T06 cargo +1.98.1 test -p quervant-core --all-features \
        --test pr13_remote_proxy -- --ignored --nocapture --test-threads=1; then
      :
    else
      PERF07H_GATE_EXIT=$?
      if test "$PERF07H_TERMINAL_EXIT" -eq 0; then
        PERF07H_TERMINAL_EXIT=$PERF07H_GATE_EXIT
      fi
    fi
    if test "$PERF07H_TERMINAL_EXIT" -ne 0; then
      exit "$PERF07H_TERMINAL_EXIT"
    fi
    ;;
esac
