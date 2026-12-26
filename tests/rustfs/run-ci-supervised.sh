#!/usr/bin/env bash
# Supervised real-RustFS CI roster.  One outer supervisor owns the capped
# provider and worker from before image preparation through verified teardown;
# nested D04 and combined runners attach to the same reservation.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
SUPERVISOR="${REPO_ROOT}/tests/fixture/supervisor.py"

if [[ -z "${QUERVANT_FIXTURE_ACTIVE:-}" ]]; then
  exec python3 "${SUPERVISOR}" exec --profile rustfs -- bash "${BASH_SOURCE[0]}" "$@"
fi

finish_cleanup() {
  local status=$?
  local cleanup_status=0
  if [[ -n "${fixture_owner_token:-}" ]]; then
    if ! python3 "${SUPERVISOR}" stop --capability "${QUERVANT_FIXTURE_CAPABILITY}" \
      --owner-token "${fixture_owner_token}"; then
      cleanup_status=1
    fi
  fi
  if ! python3 "${SUPERVISOR}" verify-cleanup --capability "${QUERVANT_FIXTURE_CAPABILITY}"; then
    cleanup_status=1
  fi
  if [[ -n "${fixture_env_file:-}" ]]; then
    rm -f "${fixture_env_file}" || cleanup_status=1
  fi
  if [[ "$cleanup_status" -ne 0 ]]; then
    printf 'run-ci-supervised: owned fixture cleanup failed\n' >&2
    if [[ "$status" -eq 0 ]]; then
      status=2
    fi
  fi
  exit "$status"
}
trap finish_cleanup EXIT
trap 'exit 143' TERM INT

fixture_phase() {
  python3 "${SUPERVISOR}" phase --capability "${QUERVANT_FIXTURE_CAPABILITY}" --label "$1"
}

run_sanitized() {
  local -a pipeline_status
  local child_status filter_status
  set +e
  "$@" 2>&1 | python3 "${REPO_ROOT}/tests/qa/run_artifact.py" filter-output
  pipeline_status=("${PIPESTATUS[@]}")
  set -e
  child_status="${pipeline_status[0]:-1}"
  filter_status="${pipeline_status[1]:-1}"
  if [[ "$filter_status" -ne 0 ]]; then
    printf 'run-ci-supervised: sanitized output filter failed\n' >&2
    exit 3
  fi
  return "$child_status"
}

printf '== prebuild exact supervised target configurations ==\n'
if ! run_sanitized cargo fetch --locked >/dev/null; then
  printf 'run-ci-supervised: cargo fetch failed\n' >&2
  exit 2
fi
PROTOC="$(python3 tests/etcd/protoc-path.py)"
export PROTOC
[ "$("$PROTOC" --version 2>/dev/null)" = "libprotoc 31.1" ] || {
  printf 'run-ci-supervised: unexpected protoc version\n' >&2
  exit 2
}
for prebuild in \
  "test --locked -p quervant-objectstore --features s3 --tests --no-run" \
  "test --locked -p quervant-core --all-features --tests --no-run" \
  "test --locked -p quervant-distributed --all-features --all-targets --no-run"; do
  # shellcheck disable=SC2086
  if ! run_sanitized cargo $prebuild >/dev/null; then
    printf 'run-ci-supervised: prebuild failed: %s\n' "$prebuild" >&2
    exit 2
  fi
done
fixture_phase "post-prebuild"

fixture_env_file="${QUERVANT_FIXTURE_SESSION_DIR}/fixture.env"
if ! python3 "${SUPERVISOR}" start --capability "${QUERVANT_FIXTURE_CAPABILITY}" \
  --env-out "${fixture_env_file}" --with-provider; then
  printf 'run-ci-supervised: owned RustFS fixture startup failed\n' >&2
  exit 2
fi
# shellcheck disable=SC1090
set -a
. "${fixture_env_file}"
set +a
fixture_owner_token="${QUERVANT_FIXTURE_RESOURCE_OWNER:-}"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="${REPO_ROOT}/tests/fixture/cargo-worker-runner.py"

run_case() {
  local label="$1"
  shift
  fixture_phase "case:${label}"
  if ! "$@"; then
    printf 'run-ci-supervised: target failed: %s\n' "$label" >&2
    exit 1
  fi
}

run_case pr13_s3_rustfs \
  run_sanitized cargo test --locked -p quervant-objectstore --features s3 \
  --test pr13_s3_rustfs -- --ignored --test-threads=1
run_case pr13_proxy_rustfs \
  run_sanitized cargo test --locked -p quervant-objectstore --features s3 \
  --test pr13_proxy_rustfs -- --ignored --test-threads=1
run_case d04_conditional \
  bash tests/rustfs/run-d04.sh
run_case publication_authority \
  bash tests/distributed/run-publication.sh
run_case pr13_remote \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr13_remote -- --ignored --test-threads=1
run_case pr13_oracle \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr13_oracle -- --ignored --test-threads=1
run_case pr13_oracle_geo \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr13_oracle_geo -- --ignored --test-threads=1
run_case pr15g_a_rustfs \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr15g_a_rustfs -- --ignored --test-threads=1
run_case pr15g_b_rustfs \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr15g_b_rustfs -- --ignored --test-threads=1
run_case pr15g_c_rustfs \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr15g_c_rustfs -- --ignored --test-threads=1
run_case pr15g_d_rustfs \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr15g_d_rustfs -- --ignored --test-threads=1
run_case perf06_b1_rustfs \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test perf06_b1_rustfs -- --ignored --test-threads=1
run_case m1_batches \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test m1_batches -- --ignored --test-threads=1
run_case pr15i_a_rustfs \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr15i_a_rustfs -- --ignored --test-threads=1
run_case pr15i_b_rustfs \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr15i_b_rustfs -- --ignored --test-threads=1
run_case m2_patches \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test m2_patches -- --ignored --test-threads=1
for i in $(seq 1 3); do
  run_case "m3_delete_by_query_${i}" \
    run_sanitized cargo test --locked -p quervant-core --all-features \
    --test m3_delete_by_query -- --ignored --test-threads=1
done
for i in $(seq 1 3); do
  run_case "m5_mutation_qualification_${i}" \
    run_sanitized cargo test --locked -p quervant-core --all-features \
    --test m5_mutation_qualification -- --ignored --test-threads=1
done
run_case pr13_remote_proxy \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr13_remote_proxy -- --ignored --test-threads=1
run_case pr13_crash_k0 \
  run_sanitized cargo test --locked -p quervant-core --all-features \
  --test pr13_crash_rustfs k0 -- --ignored --test-threads=1
for i in $(seq 1 10); do
  run_case "pr13_crash_k05_${i}" \
    run_sanitized cargo test --locked -p quervant-core --all-features \
    --test pr13_crash_rustfs k05 -- --ignored --test-threads=1
done

printf 'supervised RustFS fixture acceptance passed\n'
