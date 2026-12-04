#!/usr/bin/env bash
# Deterministic installer contract tests for the single-toolchain policy.
#
# Runs install.sh exclusively in --mock mode: no sudo, package manager,
# rustup, cargo or network invocation is performed. Each case uses its own
# owned mock state directory, and only this script's temporary root is removed.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/quervant-toolchain-install.XXXXXX")"
trap 'rm -rf -- "$TMP"' EXIT

PASS=0
FAIL=0
CASE=""
RC=0
LOG=""

ok() { PASS=$((PASS + 1)); }
bad() {
    FAIL=$((FAIL + 1))
    printf 'FAIL: %s (%s)\n' "$*" "$CASE" >&2
}
die() {
    printf 'ERROR: %s (%s)\n' "$*" "$CASE" >&2
    exit 1
}

run_case() {
    local state="$1"
    shift
    LOG="$TMP/log.$(basename -- "$state").txt"
    set +e
    bash "$ROOT/install.sh" --mock --skip-os --pm apt --os-id ubuntu \
        --mock-state "$state" "$@" >"$LOG" 2>&1
    RC=$?
    set -e
}

init_state() {
    CASE="$1 fresh"
    run_case "$TMP/$1"
    [[ "$RC" -eq 0 ]] || die "baseline mock install failed"
}

expect_rc() {
    local want="$1"
    if [[ "$RC" -eq "$want" ]]; then ok; else bad "exit $RC, expected $want"; fi
}

expect_log() {
    if grep -Fq -- "$1" "$LOG"; then ok; else bad "missing log text: $1"; fi
}

reject_log() {
    if grep -Fq -- "$1" "$LOG"; then bad "unexpected log text: $1"; else ok; fi
}

count_log() {
    local needle="$1" want="$2" got
    got="$(grep -Fc -- "$needle" "$LOG" || true)"
    if [[ "$got" == "$want" ]]; then ok; else bad "log text '$needle' appeared $got times, expected $want"; fi
}

reject_legacy_selection() {
    if grep -Eq 'toolchain install (stable|1\.85)|component add --toolchain (stable|1\.85)|rustup default (stable|1\.85)|cargo \+(stable|1\.85)' "$LOG"; then
        bad "log selects an old or floating toolchain"
    else
        ok
    fi
}

expect_lines() {
    local file="$1"
    shift
    local want actual
    want="$(printf '%s\n' "$@" | sort)"
    actual="$(sort -- "$file" 2>/dev/null || true)"
    if [[ "$want" == "$actual" ]]; then ok; else bad "state $file does not contain exactly: $*"; fi
}

expect_state() {
    if [[ -f "$1" ]] && grep -Fxq -- "$2" "$1"; then ok; else bad "state $1 lacks '$2'"; fi
}

reject_state() {
    if [[ -f "$1" ]] && grep -Fxq -- "$2" "$1"; then bad "state $1 unexpectedly contains '$2'"; else ok; fi
}

expect_missing() {
    if [[ -e "$1" ]]; then bad "unexpected state file $1"; else ok; fi
}

expect_unchanged() {
    local before="$1" after="$2"
    if [[ "$before" == "$after" ]]; then ok; else bad "state bytes changed: $3"; fi
}

state_hash() {
    (cd "$1" && sha256sum ./* 2>/dev/null | sort)
}

echo "== U01 fresh install =="
CASE=U01
state="$TMP/u01"
run_case "$state"
expect_rc 0
expect_log '--default-toolchain none'
expect_log '--no-modify-path'
count_log 'toolchain install' 1
expect_log 'rustup toolchain install 1.98.1'
expect_log 'cargo +1.98.1 install cargo-llvm-cov --locked'
expect_log 'cargo +1.98.1 install flamegraph --locked'
expect_log 'cargo +1.98.1 install cargo-run-bin --locked'
expect_log 'cargo +1.98.1 bin --sync-aliases'
reject_legacy_selection
expect_lines "$state/toolchains" 1.98.1
expect_lines "$state/components-1.98.1" rustfmt clippy llvm-tools-preview
expect_lines "$state/default" 1.98.1
expect_state "$state/cargo-tools" cargo-llvm-cov
expect_state "$state/cargo-tools" cargo-flamegraph
expect_state "$state/cargo-tools" cargo-bin

echo "== U02 idempotent rerun =="
CASE=U02
before="$(state_hash "$state")"
run_case "$state"
expect_rc 0
reject_log 'curl '
reject_log 'toolchain install'
reject_log 'component add'
reject_log 'rustup default 1.98.1'
reject_log 'cargo +1.98.1 install'
reject_log 'toolchain uninstall'
expect_log 'cargo +1.98.1 bin --sync-aliases'
expect_unchanged "$before" "$(state_hash "$state")" "idempotent rerun"

echo "== U03 missing component repair =="
CASE=U03
state="$TMP/u03"
init_state u03
grep -Fxv 'llvm-tools-preview' "$state/components-1.98.1" >"$TMP/u03.components"
cat "$TMP/u03.components" >"$state/components-1.98.1"
default_before="$(sha256sum "$state/default" | awk '{print $1}')"
run_case "$state" --skip-tools
expect_rc 0
count_log 'component add --toolchain 1.98.1 llvm-tools-preview' 1
reject_log 'toolchain install'
reject_log 'rustup default 1.98.1'
reject_log 'toolchain uninstall'
expect_lines "$state/components-1.98.1" rustfmt clippy llvm-tools-preview
expect_unchanged "$default_before" "$(sha256sum "$state/default" | awk '{print $1}')" "default after component repair"

echo "== U04 preexisting global default preserved =="
CASE=U04
state="$TMP/u04"
init_state u04
printf '%s\n' 'other-toolchain' >"$state/default"
printf '%s\n' 'other-toolchain' >>"$state/toolchains"
toolchains_before="$(sha256sum "$state/toolchains" | awk '{print $1}')"
run_case "$state"
expect_rc 0
reject_log 'rustup default 1.98.1'
reject_log 'toolchain install'
reject_log 'toolchain uninstall'
expect_log 'cargo +1.98.1 bin --sync-aliases'
expect_lines "$state/default" other-toolchain
expect_unchanged "$toolchains_before" "$(sha256sum "$state/toolchains" | awk '{print $1}')" "toolchain list"
expect_state "$state/toolchains" 1.98.1

echo "== U05 unrelated toolchain only =="
CASE=U05
state="$TMP/u05"
init_state u05
grep -Fxv '1.98.1' "$state/toolchains" >"$TMP/u05.toolchains" || true
printf '%s\n' 'other-toolchain' >>"$TMP/u05.toolchains"
cat "$TMP/u05.toolchains" >"$state/toolchains"
rm -f -- "$state/components-1.98.1"
printf '%s\n' 'other-toolchain' >"$state/default"
run_case "$state" --skip-tools
expect_rc 0
count_log 'toolchain install' 1
expect_log 'rustup toolchain install 1.98.1'
reject_log 'rustup default 1.98.1'
reject_log 'toolchain uninstall'
expect_lines "$state/default" other-toolchain
expect_lines "$state/toolchains" 1.98.1 other-toolchain
expect_lines "$state/components-1.98.1" rustfmt clippy llvm-tools-preview

echo "== U06 --skip-rust with the pin present =="
CASE=U06
state="$TMP/u06"
init_state u06
grep -Fxv 'cargo-llvm-cov' "$state/cargo-tools" >"$TMP/u06.tools"
cat "$TMP/u06.tools" >"$state/cargo-tools"
toolchains_before="$(sha256sum "$state/toolchains" | awk '{print $1}')"
run_case "$state" --skip-rust
expect_rc 0
reject_log 'curl '
reject_log 'toolchain install'
reject_log 'component add'
reject_log 'rustup default 1.98.1'
count_log 'cargo +1.98.1 install' 1
expect_log 'cargo +1.98.1 install cargo-llvm-cov --locked'
expect_log 'cargo +1.98.1 bin --sync-aliases'
expect_unchanged "$toolchains_before" "$(sha256sum "$state/toolchains" | awk '{print $1}')" "toolchain list"

echo "== U07 --skip-rust with the pin absent =="
CASE=U07
state="$TMP/u07"
run_case "$state" --skip-rust
if [[ "$RC" -ne 0 ]]; then ok; else bad "expected a nonzero exit for a missing pin"; fi
expect_log '1.98.1 is not installed'
reject_log 'curl '
reject_log 'toolchain install'
reject_log 'component add'
reject_log 'cargo +1.98.1 install'
reject_log 'bin --sync-aliases'
expect_missing "$state/toolchains"
expect_missing "$state/cargo-tools"

echo "== U08 skip flags =="
CASE=U08
state="$TMP/u08"
run_case "$state" --skip-rust --skip-tools
expect_rc 0
reject_log 'curl '
reject_log 'toolchain install'
reject_log 'component add'
reject_log 'rustup default'
reject_log 'cargo +1.98.1'
expect_missing "$state/rustup"
expect_missing "$state/toolchains"
expect_missing "$state/default"
expect_missing "$state/cargo-tools"

CASE=U08
state="$TMP/u08b"
run_case "$state" --without-flamegraph
expect_rc 0
count_log 'toolchain install' 1
expect_lines "$state/components-1.98.1" rustfmt clippy llvm-tools-preview
expect_state "$state/cargo-tools" cargo-llvm-cov
expect_state "$state/cargo-tools" cargo-bin
reject_state "$state/cargo-tools" cargo-flamegraph

echo "== U09 mock state ownership guard =="
CASE=U09
state="$TMP/u09"
mkdir -p -- "$state"
printf '%s\n' 'user-owned' >"$state/user-file.txt"
run_case "$state" --reset-mock
if [[ "$RC" -ne 0 ]]; then ok; else bad "expected --reset-mock to refuse an unmarked directory"; fi
if [[ -f "$state/user-file.txt" ]]; then ok; else bad "unmarked directory content was removed"; fi

printf '\ninstaller contract tests: %d passed, %d failed\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
