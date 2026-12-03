#!/usr/bin/env bash
# PR 7 Amendment 04 — isolated fake-tool fixture for the profiling wrapper.
#
# This helper never runs a real profiler. It copies the actual
# `benchmarks/scripts/profile-pr07.sh` wrapper byte-for-byte into five independent
# case roots and drives it with strictly validating fake `cargo` and `perf`
# executables, so the wrapper's command contract, capture behaviour and failure
# diagnostics are exercised without touching the repository's build output.
#
# Cases:
#   HF01  everything succeeds                     -> exit 0, 1/1/1 invocations, report+data
#   HF02  cargo build refuses                     -> exit 81, 1/0/0, no executable/data/report
#   HF03  perf record refuses                     -> exit 82, 1/1/0, no data/report
#   HF04  perf report refuses                     -> exit 83, 1/1/1, empty report
#   HF05  perf report "succeeds" but emits nothing-> exit 0, 1/1/1, EMPTY_REPORT
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
REAL_WRAPPER="$REPO_ROOT/benchmarks/scripts/profile-pr07.sh"
if [[ ! -f "$REAL_WRAPPER" ]]; then
    echo "FIXTURE_CONTRACT_MISMATCH: wrapper not found at $REAL_WRAPPER" >&2
    exit 84
fi

FIXTURE_ROOT="$(mktemp -d)"
cleanup() {
    local rc=$?
    if [[ "$rc" -ne 0 ]]; then
        echo "--- fixture diagnostics (rounds preserved) ---" >&2
        find "$FIXTURE_ROOT" -maxdepth 3 -name '*.trace' -o -maxdepth 3 -name '*.stderr' \
            -o -maxdepth 3 -name '*.stdout' 2>/dev/null | sort | while read -r f; do
            echo "### $f" >&2
            cat "$f" >&2 || true
        done
    fi
    rm -rf "$FIXTURE_ROOT"
    exit "$rc"
}
trap cleanup EXIT

FAILURES=0

fail() {
    FAILURES=$((FAILURES + 1))
    echo "FAIL: $*"
}

# Write the strict fake cargo into one case's bin directory.
write_fake_cargo() {
    local bin="$1"
    cat >"$bin/cargo" <<'FAKE_CARGO'
#!/usr/bin/env bash
set -uo pipefail
case_name="${QUERVANT_PROFILE_FIXTURE_CASE:-}"
root="${QUERVANT_PROFILE_FIXTURE_ROOT:-}"
trace="${QUERVANT_PROFILE_FIXTURE_TRACE:-}"
if [[ -z "$case_name" || -z "$root" || -z "$trace" ]]; then
    echo "FIXTURE_CONTRACT_MISMATCH: missing fixture environment" >&2
    exit 84
fi
case "$case_name" in
    HF01 | HF02 | HF03 | HF04 | HF05) ;;
    *)
        echo "FIXTURE_CONTRACT_MISMATCH: unknown fixture case '$case_name'" >&2
        exit 84
        ;;
esac
printf '%s\n' "cargo $*" >>"$trace/cargo.trace"
printf '%s\n' "cwd=$PWD" >>"$trace/cargo.trace"
printf '%s\n' "argc=$#" >>"$trace/cargo.trace"
for index in $(seq 1 $#); do
    printf 'arg%d=<%s>\n' "$index" "${!index}" >>"$trace/cargo.trace"
done
printf '%s\n' "debug=${CARGO_PROFILE_RELEASE_DEBUG:-}" >>"$trace/cargo.trace"
if [[ "$PWD" != "$root" ]]; then
    echo "FIXTURE_CONTRACT_MISMATCH: cargo cwd $PWD is not the fixture root $root" >&2
    exit 84
fi
if [[ "${CARGO_PROFILE_RELEASE_DEBUG:-}" != "1" ]]; then
    echo "FIXTURE_CONTRACT_MISMATCH: CARGO_PROFILE_RELEASE_DEBUG is not 1" >&2
    exit 84
fi
# Fixed expected vector, compared element by element (never a joined string).
expected_cargo=(build --release -p quervant-core --example pr07_profile)
if [[ $# -ne ${#expected_cargo[@]} ]]; then
    echo "FIXTURE_CONTRACT_MISMATCH: cargo argc $# != ${#expected_cargo[@]}" >&2
    exit 84
fi
for index in "${!expected_cargo[@]}"; do
    actual_arg="${@:$((index + 1)):1}"
    if [[ "$actual_arg" != "${expected_cargo[$index]}" ]]; then
        echo "FIXTURE_CONTRACT_MISMATCH: cargo arg $((index + 1)) '$actual_arg' != '${expected_cargo[$index]}'" >&2
        exit 84
    fi
done
if [[ "$case_name" == "HF02" ]]; then
    echo "BUILD_REFUSED" >&2
    exit 81
fi
mkdir -p "$root/target/release/examples"
cat >"$root/target/release/examples/pr07_profile" <<'STUB'
#!/usr/bin/env bash
echo "UNEXPECTED_PROFILE_EXECUTION" >&2
exit 85
STUB
chmod +x "$root/target/release/examples/pr07_profile"
exit 0
FAKE_CARGO
    chmod +x "$bin/cargo"
}

# Write the strict fake perf into one case's bin directory.
write_fake_perf() {
    local bin="$1"
    cat >"$bin/perf" <<'FAKE_PERF'
#!/usr/bin/env bash
set -uo pipefail
case_name="${QUERVANT_PROFILE_FIXTURE_CASE:-}"
root="${QUERVANT_PROFILE_FIXTURE_ROOT:-}"
out="${QUERVANT_PROFILE_FIXTURE_OUT:-}"
trace="${QUERVANT_PROFILE_FIXTURE_TRACE:-}"
if [[ -z "$case_name" || -z "$root" || -z "$out" || -z "$trace" ]]; then
    echo "FIXTURE_CONTRACT_MISMATCH: missing fixture environment" >&2
    exit 84
fi
case "$case_name" in
    HF01 | HF02 | HF03 | HF04 | HF05) ;;
    *)
        echo "FIXTURE_CONTRACT_MISMATCH: unknown fixture case '$case_name'" >&2
        exit 84
        ;;
esac
data="$out/perf.data"
stub_rel="target/release/examples/pr07_profile"

contract_mismatch() {
    printf '%s\n' "FIXTURE_CONTRACT_MISMATCH: $*" >>"$trace/perf.trace"
    echo "FIXTURE_CONTRACT_MISMATCH: $*" >&2
    exit 84
}

if [[ $# -eq 0 ]]; then
    contract_mismatch "no arguments"
fi

verb="$1"
shift

case "$verb" in
    record)
        printf '%s\n' "record $*" >>"$trace/perf.trace"
        printf '%s\n' "record_argc=$#" >>"$trace/perf.trace"
        expected_args=(-g --call-graph dwarf -o "$data" -- "$stub_rel" --workload rare-2k --seconds 20)
        if [[ $# -ne ${#expected_args[@]} ]]; then
            contract_mismatch "record argc $# != ${#expected_args[@]}"
        fi
        for index in "${!expected_args[@]}"; do
            actual_arg="${@:$((index + 1)):1}"
            if [[ "$actual_arg" != "${expected_args[$index]}" ]]; then
                contract_mismatch "record arg $((index + 1)) '$actual_arg' != '${expected_args[$index]}'"
            fi
        done
        if [[ ! -x "$root/$stub_rel" ]]; then
            contract_mismatch "profile executable is missing at $root/$stub_rel"
        fi
        if [[ "$case_name" == "HF03" ]]; then
            echo "RECORD_REFUSED" >&2
            exit 82
        fi
        cp "$trace/expected-perf-data.txt" "$data"
        exit 0
        ;;
    report)
        printf '%s\n' "report $*" >>"$trace/perf.trace"
        printf '%s\n' "report_argc=$#" >>"$trace/perf.trace"
        expected_args=(--stdio -i "$data")
        if [[ $# -ne ${#expected_args[@]} ]]; then
            contract_mismatch "report argc $# != ${#expected_args[@]}"
        fi
        for index in "${!expected_args[@]}"; do
            actual_arg="${@:$((index + 1)):1}"
            if [[ "$actual_arg" != "${expected_args[$index]}" ]]; then
                contract_mismatch "report arg $((index + 1)) '$actual_arg' != '${expected_args[$index]}'"
            fi
        done
        if [[ ! -f "$data" ]]; then
            contract_mismatch "perf data is missing at $data"
        fi
        if ! cmp -s "$data" "$trace/expected-perf-data.txt"; then
            contract_mismatch "perf data bytes differ from the exact synthetic payload"
        fi
        if [[ "$case_name" == "HF04" ]]; then
            echo "REPORT_REFUSED" >&2
            exit 83
        fi
        if [[ "$case_name" == "HF05" ]]; then
            exit 0
        fi
        printf 'fake perf report\n'
        exit 0
        ;;
    *)
        contract_mismatch "unexpected perf verb '$verb'"
        ;;
esac
FAKE_PERF
    chmod +x "$bin/perf"
}

# Count invocations recorded in a case's trace file (0 when absent).
count_invocations() {
    local trace_file="$1" prefix="$2"
    if [[ ! -f "$trace_file" ]]; then
        echo 0
        return
    fi
    grep -c "^${prefix} " "$trace_file" 2>/dev/null || true
}

run_case() {
    local case_name="$1"
    local case_dir="$FIXTURE_ROOT/$case_name"
    local repo="$case_dir/repo"
    local out="$repo/out"
    local trace="$case_dir/trace"

    mkdir -p "$repo/benchmarks/scripts" "$case_dir/bin" "$out" "$trace"
    cp "$REAL_WRAPPER" "$repo/benchmarks/scripts/profile-pr07.sh"
    if ! cmp -s "$REAL_WRAPPER" "$repo/benchmarks/scripts/profile-pr07.sh"; then
        fail "$case_name: copied wrapper differs from the repository wrapper"
        return
    fi
    write_fake_cargo "$case_dir/bin"
    write_fake_perf "$case_dir/bin"
    # The exact prescribed synthetic payloads, written once and compared byte-wise.
    printf 'fake perf data\n' >"$trace/expected-perf-data.txt"
    printf 'fake perf report\n' >"$trace/expected-perf-report.txt"

    local rc=0
    set +e
    (
        cd "$repo"
        PATH="$case_dir/bin:$PATH" \
            QUERVANT_PROFILE_FIXTURE_CASE="$case_name" \
            QUERVANT_PROFILE_FIXTURE_ROOT="$repo" \
            QUERVANT_PROFILE_FIXTURE_OUT="$out" \
            QUERVANT_PROFILE_FIXTURE_TRACE="$trace" \
            bash "$repo/benchmarks/scripts/profile-pr07.sh" \
                --mode perf --workload rare-2k --out "$out" \
                >"$trace/wrapper.stdout" 2>"$trace/wrapper.stderr"
    )
    rc=$?
    set -e

    local cargo_count record_count report_count
    cargo_count="$(count_invocations "$trace/cargo.trace" cargo)"
    record_count="$(count_invocations "$trace/perf.trace" record)"
    report_count="$(count_invocations "$trace/perf.trace" report)"

    local stub="$repo/target/release/examples/pr07_profile"
    local data="$out/perf.data"
    local report="$out/perf-report.txt"
    local report_state="absent"
    if [[ -f "$report" ]]; then
        if [[ -s "$report" ]]; then
            report_state="nonempty"
        else
            report_state="empty"
        fi
    fi

    local expected_rc expected_counts diagnostic
    case "$case_name" in
        HF01) expected_rc=0; expected_counts="1/1/1"; diagnostic="" ;;
        HF02) expected_rc=81; expected_counts="1/0/0"; diagnostic="BUILD_REFUSED" ;;
        HF03) expected_rc=82; expected_counts="1/1/0"; diagnostic="RECORD_REFUSED" ;;
        HF04) expected_rc=83; expected_counts="1/1/1"; diagnostic="REPORT_REFUSED" ;;
        HF05) expected_rc=0; expected_counts="1/1/1"; diagnostic="EMPTY_REPORT" ;;
        *) fail "$case_name: unknown case"; return ;;
    esac

    local actual_counts="$cargo_count/$record_count/$report_count"
    local observed="rc=$rc counts=$actual_counts report=$report_state"
    if [[ -n "$diagnostic" && "$diagnostic" != "EMPTY_REPORT" ]]; then
        if ! grep -q "$diagnostic" "$trace/wrapper.stderr"; then
            fail "$case_name: expected stderr diagnostic $diagnostic (observed: $observed)"
        fi
    fi

    if [[ "$rc" -ne "$expected_rc" ]]; then
        fail "$case_name: wrapper exit $rc != $expected_rc (observed: $observed)"
    fi
    if [[ "$actual_counts" != "$expected_counts" ]]; then
        fail "$case_name: invocation counts $actual_counts != $expected_counts"
    fi

    case "$case_name" in
        HF01)
            [[ -x "$stub" ]] || fail "HF01: profile executable missing or not executable"
            [[ -f "$data" ]] && cmp -s "$data" "$trace/expected-perf-data.txt" \
                || fail "HF01: perf data bytes are not 'fake perf data'"
            [[ -f "$report" ]] && cmp -s "$report" "$trace/expected-perf-report.txt" \
                || fail "HF01: report bytes are not 'fake perf report'"
            ;;
        HF02)
            [[ ! -e "$stub" ]] || fail "HF02: executable must not exist after a build refusal"
            [[ ! -e "$data" ]] || fail "HF02: perf data must not exist after a build refusal"
            [[ ! -e "$report" ]] || fail "HF02: report must not exist after a build refusal"
            ;;
        HF03)
            [[ -x "$stub" ]] || fail "HF03: executable should exist after a successful build"
            [[ ! -e "$data" ]] || fail "HF03: perf data must not exist after a record refusal"
            [[ ! -e "$report" ]] || fail "HF03: report must not exist after a record refusal"
            ;;
        HF04)
            [[ -x "$stub" ]] || fail "HF04: executable should exist"
            [[ -f "$data" ]] && cmp -s "$data" "$trace/expected-perf-data.txt" \
                || fail "HF04: perf data should hold the successful synthetic payload"
            [[ "$report_state" == "empty" ]] \
                || fail "HF04: report should exist with zero bytes (observed $report_state)"
            ;;
        HF05)
            [[ -x "$stub" ]] || fail "HF05: executable should exist"
            [[ -f "$data" ]] && cmp -s "$data" "$trace/expected-perf-data.txt" \
                || fail "HF05: perf data should hold the successful synthetic payload"
            [[ "$report_state" == "empty" ]] \
                || fail "HF05: empty-report case must produce a zero-byte report (observed $report_state)"
            if [[ -s "$report" ]]; then
                fail "HF05: an empty report must never be accepted as a capture"
            fi
            ;;
    esac

    local classification="$diagnostic"
    if [[ "$case_name" == "HF01" ]]; then
        classification="CAPTURED"
    fi
    echo "case=$case_name expected_rc=$expected_rc actual_rc=$rc expected_counts=$expected_counts actual_counts=$actual_counts report=$report_state classification=$classification"
    echo "  wrapper stdout: $(tr '\n' ' ' <"$trace/wrapper.stdout")"
    echo "  wrapper stderr: $(tr '\n' ' ' <"$trace/wrapper.stderr")"
}

for case_name in HF01 HF02 HF03 HF04 HF05; do
    run_case "$case_name"
done

if [[ "$FAILURES" -ne 0 ]]; then
    echo "fixture failures: $FAILURES"
    exit 1
fi
echo "fixture cases passed: 5"
exit 0
