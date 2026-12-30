# Shared by the RustFS and etcd runners. Each supplies run_sanitized_capture,
# artifact_dir, capture_filter_failed and EXIT cleanup of observation_dir.
# Pass the selected identity for an exact test or an empty string for a
# broad target. Only a single failed case may receive the observations.
# Isolate each Cargo test invocation. Diagnostics cannot affect the Cargo status,
# the sanitized proof stream or the existing failure classifier.
capture_test() {
  local root="$1" selected="$2" started="$SECONDS" status=0
  shift 2
  if observation_dir="$(umask 077 && mktemp -d "${TMPDIR:-/tmp}/quervant-observe.XXXXXX")" \
    && (umask 077 && : > "$observation_dir/observations.jsonl"); then
    QUERVANT_TEST_OBSERVATIONS="$observation_dir/observations.jsonl" \
      run_sanitized_capture "$@" || status=$?
    if [[ "$status" -ne 0 && "$capture_filter_failed" -eq 0 ]]; then
      python3 "${root}/tests/qa/publication_diagnostics.py" \
        --dir "$observation_dir" --destination "$artifact_dir" --case "$selected" \
        --elapsed "$((SECONDS - started))" --status "$status" || true
    fi
  else
    printf 'publication diagnostics unavailable\n' >&2
    QUERVANT_TEST_OBSERVATIONS="" run_sanitized_capture "$@" || status=$?
  fi
  if [[ -n "$observation_dir" ]]; then
    rm -rf -- "$observation_dir" || true
    observation_dir=""
  fi
  return "$status"
}
