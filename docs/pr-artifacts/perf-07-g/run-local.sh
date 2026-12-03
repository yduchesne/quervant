#!/usr/bin/env bash
# One source-qualified local gate. Evidence must be outside the repository.
# Usage: PERF07G_EXPECTED_HEAD=<full SHA> PERF07G_EVIDENCE=<absolute directory> \
#          bash docs/pr-artifacts/perf-07-g/run-local.sh T01 cargo +1.98.1 ...
set -euo pipefail
: "${PERF07G_EXPECTED_HEAD:?export the full frozen commit SHA}"
: "${PERF07G_EVIDENCE:?export an absolute external evidence directory}"
if [[ ! "$PERF07G_EXPECTED_HEAD" =~ ^[0-9a-f]{40}$ ]] || [[ "$PERF07G_EVIDENCE" != /* ]]; then
  echo 'PERF07G_LOGGER_ERROR: full SHA and absolute evidence path required' >&2
  exit 2
fi
if test "$#" -lt 2 || [[ ! "$1" =~ ^[A-Za-z0-9][A-Za-z0-9_-]*$ ]]; then
  echo 'PERF07G_LOGGER_ERROR: safe gate label and command argv required' >&2
  exit 2
fi
PERF07G_LABEL="$1"
shift
PERF07G_REPO="$(git rev-parse --show-toplevel)"
python3 - "$PERF07G_REPO" "$PERF07G_EVIDENCE" <<'PY'
import os
import sys
repo, evidence = map(os.path.realpath, sys.argv[1:])
if os.path.commonpath([repo, evidence]) == repo:
    raise SystemExit('PERF07G_LOGGER_ERROR: evidence must be outside source tree')
PY
mkdir -p -- "$PERF07G_EVIDENCE"
PERF07G_GATE_DIR="$PERF07G_EVIDENCE/$PERF07G_LABEL"
# Refuse all existing labels, including partial or failed attempts.
mkdir -- "$PERF07G_GATE_DIR"
PERF07G_LOG_FAILURE=0
perf07g_identity() {
  python3 - "$PERF07G_EXPECTED_HEAD" <<'PY'
import os
import subprocess
import sys
expected = sys.argv[1]
head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
tree = subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], text=True).strip()
status = subprocess.check_output(['git', 'status', '--porcelain=v1', '--untracked-files=all'], text=True)
print(f'expected_head={expected}\nhead={head}\ntree={tree}\ncwd={os.getcwd()}\nstatus_begin\n{status}status_end', flush=True)
for name in ['QUERVANT_PR15I_D3C_STRATEGY', 'QUERVANT_PR15I_D3C_PREFILTER_PROFILE']:
    print(f'{name}_present={name in os.environ}', flush=True)
    if name in os.environ:
        raise SystemExit('PERF07G_LOGGER_ERROR: experiment override must be absent')
if head != expected or status:
    raise SystemExit('PERF07G_LOGGER_ERROR: frozen HEAD or clean-source condition failed')
PY
}
printf '%q ' "$@" > "$PERF07G_GATE_DIR/argv.txt"
printf '\n' >> "$PERF07G_GATE_DIR/argv.txt"
pwd -P > "$PERF07G_GATE_DIR/cwd.txt"
date -u +'%Y-%m-%dT%H:%M:%SZ' > "$PERF07G_GATE_DIR/start.utc"
PERF07G_BEFORE=0
perf07g_identity > "$PERF07G_GATE_DIR/source-before.txt" 2>&1 || PERF07G_BEFORE=$?
if test "$PERF07G_BEFORE" -ne 0; then
  printf 'source_before_exit=%s\ncommand_exit=NOT_RUN\ntee_exit=NOT_RUN\nsource_after_exit=NOT_RUN\n' "$PERF07G_BEFORE" > "$PERF07G_GATE_DIR/status.txt"
  date -u +'%Y-%m-%dT%H:%M:%SZ' > "$PERF07G_GATE_DIR/end.utc"
  cat "$PERF07G_GATE_DIR/source-before.txt" >&2
  exit 2
fi
# Capture both statuses in the first statement after the pipeline.
if "$@" 2>&1 | tee "$PERF07G_GATE_DIR/output.log"; then
  PERF07G_STATUSES=("${PIPESTATUS[@]}")
else
  PERF07G_STATUSES=("${PIPESTATUS[@]}")
fi
PERF07G_AFTER=0
perf07g_identity > "$PERF07G_GATE_DIR/source-after.txt" 2>&1 || PERF07G_AFTER=$?
date -u +'%Y-%m-%dT%H:%M:%SZ' > "$PERF07G_GATE_DIR/end.utc" || PERF07G_LOG_FAILURE=1
printf 'source_before_exit=%s\ncommand_exit=%s\ntee_exit=%s\nsource_after_exit=%s\nmetadata_exit=%s\n' \
  "$PERF07G_BEFORE" "${PERF07G_STATUSES[0]}" "${PERF07G_STATUSES[1]}" "$PERF07G_AFTER" "$PERF07G_LOG_FAILURE" \
  > "$PERF07G_GATE_DIR/status.txt" || PERF07G_LOG_FAILURE=1
if test "${PERF07G_STATUSES[0]}" -ne 0; then exit "${PERF07G_STATUSES[0]}"; fi
if test "${PERF07G_STATUSES[1]}" -ne 0 || test "$PERF07G_AFTER" -ne 0 || test "$PERF07G_LOG_FAILURE" -ne 0; then exit 2; fi
