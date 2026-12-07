#!/usr/bin/env bash
#
# D04-A fail-closed real-RustFS runner.
#
# Uses a complete externally supplied QUERVANT_RUSTFS_* configuration without
# owning or deleting that service. Otherwise starts the existing digest-pinned
# RustFS 1.0.7 compose fixture under a unique project, exports disposable
# credentials and removes only its own project/volume. Missing infrastructure or
# a failed test is a non-zero failure, never a SKIP-success.
set -euo pipefail

readonly SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly COMPOSE_FILE="${SCRIPT_DIR}/compose.yaml"
readonly TEST_TARGET="d04_conditional_rustfs"

log() { printf '[rustfs-d04] %s\n' "$*"; }
fail() {
  printf '[rustfs-d04] ERROR: %s\n' "$*" >&2
  exit 1
}

required_env=(
  QUERVANT_RUSTFS_ENDPOINT
  QUERVANT_RUSTFS_REGION
  QUERVANT_RUSTFS_BUCKET
  QUERVANT_RUSTFS_ACCESS_KEY
  QUERVANT_RUSTFS_SECRET_KEY
)

missing=0
present=0
for name in "${required_env[@]}"; do
  if [[ -n "${!name:-}" ]]; then
    present=$((present + 1))
  else
    missing=$((missing + 1))
  fi
done

owned_project=0
runtime=""
project=""

cleanup() {
  if [[ "$owned_project" == "1" && -n "$runtime" && -n "$project" ]]; then
    log "stopping and removing only the owned RustFS project ${project}"
    "$runtime" compose -p "$project" -f "$COMPOSE_FILE" down -v --remove-orphans >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

if [[ "$present" -gt 0 && "$missing" -gt 0 ]]; then
  fail "partial QUERVANT_RUSTFS_* configuration: supply all five variables or none"
fi

if [[ "$present" -eq 0 ]]; then
  if command -v podman >/dev/null 2>&1; then
    runtime=podman
  elif command -v docker >/dev/null 2>&1; then
    runtime=docker
  else
    fail "no container runtime (podman/docker) available for the owned RustFS fixture"
  fi

  project="quervant-d04-rustfs-$$-$(date +%s)"
  port="${RUSTFS_PORT:-$((20000 + RANDOM % 20000))}"
  console_port="${RUSTFS_CONSOLE_PORT:-$((port + 1))}"
  export RUSTFS_PORT="$port"
  export RUSTFS_CONSOLE_PORT="$console_port"
  export RUSTFS_ACCESS_KEY="quervant-d04-access-$$"
  export RUSTFS_SECRET_KEY="quervant-d04-secret-$$"
  export QUERVANT_RUSTFS_ENDPOINT="http://127.0.0.1:${port}"
  export QUERVANT_RUSTFS_REGION="us-east-1"
  export QUERVANT_RUSTFS_BUCKET="quervant-d04-$$"
  export QUERVANT_RUSTFS_ACCESS_KEY="$RUSTFS_ACCESS_KEY"
  export QUERVANT_RUSTFS_SECRET_KEY="$RUSTFS_SECRET_KEY"
  owned_project=1

  log "starting digest-pinned RustFS fixture in project ${project} on port ${port}"
  "$runtime" compose -p "$project" -f "$COMPOSE_FILE" up -d

  log "waiting for the S3 API health endpoint"
  healthy=0
  for _ in $(seq 1 90); do
    if curl -fsS "${QUERVANT_RUSTFS_ENDPOINT}/health" >/dev/null 2>&1; then
      healthy=1
      break
    fi
    sleep 1
  done
  if [[ "$healthy" != "1" ]]; then
    fail "owned RustFS fixture did not become healthy at ${QUERVANT_RUSTFS_ENDPOINT}/health"
  fi
else
  log "using the supplied external RustFS service without owning or deleting it"
fi

if [[ ! -d "${SCRIPT_DIR}/../../crates/quervant-objectstore" ]]; then
  fail "objectstore test sources are unavailable"
fi

log "running ${TEST_TARGET} serially against ${QUERVANT_RUSTFS_ENDPOINT}"
if ! cargo test --locked -p quervant-objectstore --features s3 --test "$TEST_TARGET" -- --ignored --test-threads=1; then
  fail "${TEST_TARGET} failed"
fi
log "D04 conditional-update real-RustFS acceptance passed"
