#!/usr/bin/env bash
set -euo pipefail

: "${PERF07F_SERVICE_MODE:?export construction or terminal}"
: "${PERF07F_EXPECTED_HEAD:?export the full qualifying commit SHA}"
: "${PERF07F_EVIDENCE:?export an absolute evidence directory}"
case "$PERF07F_SERVICE_MODE" in
  construction|terminal) ;;
  *) echo 'PERF07_F_BLOCKED: invalid service mode' >&2; exit 2 ;;
esac
case "$PERF07F_EVIDENCE" in
  /*) ;;
  *) echo 'PERF07_F_BLOCKED: evidence directory must be absolute' >&2; exit 2 ;;
esac
if [[ ! "$PERF07F_EXPECTED_HEAD" =~ ^[0-9a-f]{40}$ ]]; then
  echo 'PERF07_F_BLOCKED: expected head must be a full lowercase commit SHA' >&2
  exit 2
fi
mkdir -p -- "$PERF07F_EVIDENCE"
PERF07F_SESSION="$(mktemp -d "${PERF07F_EVIDENCE}/rustfs-${PERF07F_SERVICE_MODE}-$(date -u +%Y%m%dT%H%M%SZ)-XXXXXX")"
PERF07F_RUNTIME=''
PERF07F_CONTAINER_ID=''
PERF07F_CREATE_ATTEMPTED=0
PERF07F_LOGGING_FAILED=0
PERF07F_IMAGE='rustfs/rustfs@sha256:1803faef57627e2d9c2e7d89d655d712ddded5389040054987163043fecb6a3c'
PERF07F_RUN="$(date +%s)-$$"
PERF07F_CONTAINER="quervant-perf07f-${PERF07F_RUN}"

# A label is used once per session. Keep the exact argv separately from raw
# output; none of the commands passed here contains credential values.
perf07f_log() {
  local label="$1"
  shift
  local -a statuses
  local timing_failed=0
  if test -e "$PERF07F_SESSION/$label.log" ||
     test -e "$PERF07F_SESSION/$label.exit" ||
     test -e "$PERF07F_SESSION/$label.command"; then
    echo "PERF07_F_BLOCKED: evidence label already exists: $label" >&2
    PERF07F_LOGGING_FAILED=1
    return 2
  fi
  printf '%q ' "$@" > "$PERF07F_SESSION/$label.command" || { PERF07F_LOGGING_FAILED=1; return 2; }
  printf '\n' >> "$PERF07F_SESSION/$label.command" || { PERF07F_LOGGING_FAILED=1; return 2; }
  date -u +'%Y-%m-%dT%H:%M:%SZ' > "$PERF07F_SESSION/$label.start" || {
    PERF07F_LOGGING_FAILED=1
    return 2
  }
  if "$@" 2>&1 | tee "$PERF07F_SESSION/$label.log"; then
    statuses=("${PIPESTATUS[@]}")
  else
    statuses=("${PIPESTATUS[@]}")
  fi
  printf 'command_exit=%s\ntee_exit=%s\n' "${statuses[0]}" "${statuses[1]}" \
    > "$PERF07F_SESSION/$label.exit" || { PERF07F_LOGGING_FAILED=1; return 2; }
  if ! date -u +'%Y-%m-%dT%H:%M:%SZ' > "$PERF07F_SESSION/$label.end"; then
    PERF07F_LOGGING_FAILED=1
    timing_failed=1
  fi
  if test "${statuses[1]}" -ne 0; then PERF07F_LOGGING_FAILED=1; fi
  if test "${statuses[0]}" -ne 0; then return "${statuses[0]}"; fi
  if test "${statuses[1]}" -ne 0; then return 2; fi
  if test "$timing_failed" -ne 0; then return 2; fi
}

perf07f_source_check() {
  local label="$1"
  perf07f_log "$label" python3 - "$PERF07F_EXPECTED_HEAD" <<'PY'
import subprocess
import sys

expected = sys.argv[1]
head = subprocess.check_output(['git', 'rev-parse', '--verify', 'HEAD'], text=True).strip()
tree = subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], text=True).strip()
print(f'expected_head={expected}\nactual_head={head}\nactual_tree={tree}', flush=True)
if head != expected:
    raise SystemExit('PERF07_F_BLOCKED: HEAD changed or does not match the qualified candidate')
for argv in (
    ['git', 'diff', '--quiet', '--'],
    ['git', 'diff', '--cached', '--quiet', '--'],
):
    result = subprocess.run(argv, check=False)
    print(f'{argv!r} exit={result.returncode}', flush=True)
    if result.returncode != 0:
        raise SystemExit('PERF07_F_BLOCKED: tracked source/index changed during qualification')
PY
}

perf07f_gate() {
  local label="$1"
  shift
  local result=0
  perf07f_source_check "source-before-$label" || return $?
  if perf07f_log "$label" "$@"; then :; else result=$?; fi
  if perf07f_source_check "source-after-$label"; then :; else
    if test "$result" -eq 0; then result=2; fi
  fi
  return "$result"
}

perf07f_cleanup() {
  local result=$?
  local cleanup_failed=0
  local runtime_ok=0
  local listing_ok=0
  local -a listing_statuses
  trap - EXIT
  if test "$PERF07F_CREATE_ATTEMPTED" -eq 1 && test -z "$PERF07F_CONTAINER_ID"; then
    echo 'PERF07_F_BLOCKED: create was attempted without an exact returned ID; cleanup ownership is unresolved' >&2
    cleanup_failed=1
  fi
  if test -n "$PERF07F_CONTAINER_ID"; then
    if perf07f_log cleanup-remove "$PERF07F_RUNTIME" rm --force --volumes "$PERF07F_CONTAINER_ID"; then
      :
    else
      cleanup_failed=1
    fi
    # A failed inspect is not evidence of absence. Require a responsive runtime
    # and a successful full-ID listing after removal, then check that exact ID.
    if "$PERF07F_RUNTIME" info > /dev/null 2> "$PERF07F_SESSION/cleanup-runtime-info.log"; then
      printf 'command_exit=0\n' > "$PERF07F_SESSION/cleanup-runtime-info.exit"
      runtime_ok=1
    else
      printf 'command_exit=%s\n' "$?" > "$PERF07F_SESSION/cleanup-runtime-info.exit"
      cleanup_failed=1
    fi
    # Keep stderr separate: a successful runtime may emit a warning, which is
    # evidence to retain but is not one of the returned container IDs.
    printf '%q ps --all --no-trunc --quiet\n' "$PERF07F_RUNTIME" \
      > "$PERF07F_SESSION/cleanup-container-list.command"
    if "$PERF07F_RUNTIME" ps --all --no-trunc --quiet \
        2> "$PERF07F_SESSION/cleanup-container-list.stderr" | \
        tee "$PERF07F_SESSION/cleanup-container-list.stdout"; then
      listing_statuses=("${PIPESTATUS[@]}")
    else
      listing_statuses=("${PIPESTATUS[@]}")
    fi
    printf 'command_exit=%s\ntee_exit=%s\n' "${listing_statuses[0]}" "${listing_statuses[1]}" \
      > "$PERF07F_SESSION/cleanup-container-list.exit"
    if test "${listing_statuses[0]}" -eq 0 && test "${listing_statuses[1]}" -eq 0; then
      listing_ok=1
    else
      cleanup_failed=1
    fi
    if test "$runtime_ok" -eq 1 && test "$listing_ok" -eq 1; then
      if perf07f_log cleanup-prove-absence python3 - "$PERF07F_CONTAINER_ID" \
          "$PERF07F_SESSION/cleanup-container-list.stdout" <<'PY'
from pathlib import Path
import re
import sys

container_id = sys.argv[1]
ids = [line.strip() for line in Path(sys.argv[2]).read_text().splitlines() if line.strip()]
if any(re.fullmatch(r'[0-9a-f]{64}', item) is None for item in ids):
    raise SystemExit('PERF07_F_BLOCKED: container listing did not contain only full IDs')
if container_id in ids:
    raise SystemExit('PERF07_F_BLOCKED: exact task container still exists')
print(f'exact_container_absent={container_id}')
PY
      then
        :
      else
        cleanup_failed=1
      fi
    fi
  fi
  if perf07f_source_check source-at-session-exit; then :; else cleanup_failed=1; fi
  if test "$PERF07F_LOGGING_FAILED" -ne 0; then cleanup_failed=1; fi
  if test "$cleanup_failed" -ne 0; then
    echo 'PERF07_F_BLOCKED: source identity or task cleanup remains unresolved' >&2
    if test "$result" -eq 0; then result=2; fi
  fi
  printf 'session_exit=%s\ncleanup_failed=%s\n' "$result" "$cleanup_failed" \
    > "$PERF07F_SESSION/session.exit" || result=2
  printf 'PERF07F_SERVICE_SESSION mode=%s evidence=%s exit=%s\n' \
    "$PERF07F_SERVICE_MODE" "$PERF07F_SESSION" "$result"
  exit "$result"
}
trap perf07f_cleanup EXIT

perf07f_source_check source-before-service
perf07f_log stable-rustc rustc +stable --version --verbose
perf07f_log stable-cargo cargo +stable --version

# Runtime information is used only as an availability check. Suppress its
# configuration output and retain the status/error, without environment dumps.
if command -v podman >/dev/null 2>&1; then
  if podman info >/dev/null 2> "$PERF07F_SESSION/podman-info.log"; then
    printf 'command_exit=0\n' > "$PERF07F_SESSION/podman-info.exit"
    PERF07F_RUNTIME=podman
  else
    printf 'command_exit=%s\n' "$?" > "$PERF07F_SESSION/podman-info.exit"
  fi
fi
if test -z "$PERF07F_RUNTIME" && command -v docker >/dev/null 2>&1; then
  if docker info >/dev/null 2> "$PERF07F_SESSION/docker-info.log"; then
    printf 'command_exit=0\n' > "$PERF07F_SESSION/docker-info.exit"
    PERF07F_RUNTIME=docker
  else
    printf 'command_exit=%s\n' "$?" > "$PERF07F_SESSION/docker-info.exit"
  fi
fi
if test -z "$PERF07F_RUNTIME"; then
  echo 'PERF07_F_BLOCKED: no working container runtime' >&2
  exit 2
fi

perf07f_log port-check python3 - "$PERF07F_SESSION/selected-port.txt" <<'PY'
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
    raise SystemExit('PERF07_F_BLOCKED: all three authorized ports unavailable')
PY
PERF07F_PORT="$(cat "$PERF07F_SESSION/selected-port.txt")"
case "$PERF07F_PORT" in
  19007|19017|19027) ;;
  *) echo 'PERF07_F_BLOCKED: invalid selected port' >&2; exit 2 ;;
esac

# Capture stdout separately: it is the exact container ID, never inferred from
# a name or an arbitrary last line. Credential-bearing argv is not logged.
PERF07F_CREATE_STATUS=0
PERF07F_CREATE_ATTEMPTED=1
if "$PERF07F_RUNTIME" create \
    --name "$PERF07F_CONTAINER" \
    --publish "127.0.0.1:${PERF07F_PORT}:9000" \
    --env RUSTFS_ACCESS_KEY=quervanttest \
    --env RUSTFS_SECRET_KEY=quervantsecret \
    "$PERF07F_IMAGE" \
    > "$PERF07F_SESSION/create.stdout" 2> "$PERF07F_SESSION/create.stderr"; then
  :
else
  PERF07F_CREATE_STATUS=$?
fi
printf 'command_exit=%s\n' "$PERF07F_CREATE_STATUS" > "$PERF07F_SESSION/create.exit"
PERF07F_CREATED_ID="$(cat "$PERF07F_SESSION/create.stdout")"
if [[ "$PERF07F_CREATED_ID" =~ ^[0-9a-f]{64}$ ]]; then
  PERF07F_CONTAINER_ID="$PERF07F_CREATED_ID"
fi
if test "$PERF07F_CREATE_STATUS" -ne 0; then
  cat "$PERF07F_SESSION/create.stderr" >&2
  exit "$PERF07F_CREATE_STATUS"
fi
if test -z "$PERF07F_CONTAINER_ID"; then
  echo 'PERF07_F_BLOCKED: create did not return an exact full container ID; preserve evidence' >&2
  exit 2
fi
perf07f_log start "$PERF07F_RUNTIME" start "$PERF07F_CONTAINER_ID"
perf07f_log identity "$PERF07F_RUNTIME" inspect --format '{{.Id}} {{.Image}}' "$PERF07F_CONTAINER_ID"

PERF07F_HEALTHY=0
for PERF07F_PROBE in $(seq 1 30); do
  if perf07f_log "health-$PERF07F_PROBE" curl --fail --silent --show-error --max-time 5 \
      "http://127.0.0.1:${PERF07F_PORT}/health"; then
    PERF07F_HEALTHY=1
    break
  fi
  if test "$PERF07F_LOGGING_FAILED" -ne 0; then
    echo 'PERF07_F_BLOCKED: health evidence could not be recorded faithfully' >&2
    exit 2
  fi
  sleep 1
done
if test "$PERF07F_HEALTHY" -ne 1; then
  echo 'PERF07_F_BLOCKED: pinned RustFS did not become healthy within 30 probes' >&2
  exit 2
fi

export QUERVANT_RUSTFS_ENDPOINT="http://127.0.0.1:${PERF07F_PORT}"
export QUERVANT_RUSTFS_REGION=us-east-1
export QUERVANT_RUSTFS_BUCKET="quervant-perf07f-${PERF07F_RUN}"
export QUERVANT_RUSTFS_ACCESS_KEY=quervanttest
export QUERVANT_RUSTFS_SECRET_KEY=quervantsecret
printf 'runtime=%s\nrequested_image=%s\ncontainer_id=%s\nendpoint=%s\nregion=%s\nbucket=%s\nhealth_probe=%s\n' \
  "$PERF07F_RUNTIME" "$PERF07F_IMAGE" "$PERF07F_CONTAINER_ID" \
  "$QUERVANT_RUSTFS_ENDPOINT" "$QUERVANT_RUSTFS_REGION" "$QUERVANT_RUSTFS_BUCKET" \
  "$PERF07F_PROBE" > "$PERF07F_SESSION/topology.txt"
cat "$PERF07F_SESSION/topology.txt"

case "$PERF07F_SERVICE_MODE" in
  construction)
    perf07f_gate focused-rf01 cargo +stable test -p quervant-core --all-features \
      --test pr15g_b_rustfs perf07f_rf01_real_rustfs_bounded_execution_lifecycle \
      -- --ignored --exact --nocapture --test-threads=1
    ;;
  terminal)
    # Independent groups all run once. Preserve failures; do not retry.
    PERF07F_TERMINAL_EXIT=0
    if perf07f_gate T04 cargo +stable test -p quervant-core --all-features \
        --test pr15g_b_rustfs -- --ignored --nocapture --test-threads=1; then
      :
    else
      PERF07F_TERMINAL_EXIT=$?
    fi
    if perf07f_gate T05 cargo +stable test -p quervant-core --all-features \
        --test perf06_b1_rustfs -- --ignored --nocapture --test-threads=1; then
      :
    else
      PERF07F_GATE_EXIT=$?
      if test "$PERF07F_TERMINAL_EXIT" -eq 0; then
        PERF07F_TERMINAL_EXIT=$PERF07F_GATE_EXIT
      fi
    fi
    if perf07f_gate T06 cargo +stable test -p quervant-core --all-features \
        --test pr13_remote_proxy -- --ignored --nocapture --test-threads=1; then
      :
    else
      PERF07F_GATE_EXIT=$?
      if test "$PERF07F_TERMINAL_EXIT" -eq 0; then
        PERF07F_TERMINAL_EXIT=$PERF07F_GATE_EXIT
      fi
    fi
    if test "$PERF07F_TERMINAL_EXIT" -ne 0; then
      exit "$PERF07F_TERMINAL_EXIT"
    fi
    ;;
esac
