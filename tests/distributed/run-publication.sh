#!/usr/bin/env bash
# D04-P2 fail-closed combined runner: owned three-member etcd plus real RustFS.
#
# Installs the pinned official etcd v3.6.17 release into an owned temporary
# directory, resolves the pinned vendored protoc, and invokes the existing
# RustFS runner in `--publication` mode. The RustFS runner owns or uses its
# complete five-variable service contract and the Rust target owns the etcd
# cluster. A missing prerequisite, partial environment or failed Cargo result is
# a non-zero failure, never a SKIP-success.
#
# Usage:
#   tests/distributed/run-publication.sh
#   tests/distributed/run-publication.sh --integration-smoke
#   tests/distributed/run-publication.sh --authority-smoke
#   tests/distributed/run-publication.sh --authority-rpc-smoke
#   tests/distributed/run-publication.sh --reader-smoke
#   tests/distributed/run-publication.sh --writer-smoke
#   tests/distributed/run-publication.sh --writer-f2-smoke
#
# The no-argument form is the mandatory combined runner. The optional
# `--integration-smoke` form uses the same owned-service and toolchain setup but
# selects only the D04-I R2 real-boundary case. `--authority-smoke` selects only
# the D05-E R1 publication-service case. `--reader-smoke` selects the D05-C R01,
# R05b and R07-R11 reader cases for incremental feedback.
set -euo pipefail

if [ "$#" -gt 1 ]; then
  printf 'usage: run-publication.sh [--integration-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke]\n' >&2
  exit 2
fi
mode="full"
if [ "$#" -eq 1 ]; then
  case "$1" in
    --integration-smoke) mode="integration-smoke" ;;
    --authority-smoke) mode="authority-smoke" ;;
    --authority-rpc-smoke) mode="authority-rpc-smoke" ;;
    --reader-smoke) mode="reader-smoke" ;;
    --writer-smoke) mode="writer-smoke" ;;
    --writer-f2-smoke) mode="writer-f2-smoke" ;;
    *)
      printf 'usage: run-publication.sh [--integration-smoke|--authority-smoke|--authority-rpc-smoke|--reader-smoke|--writer-smoke|--writer-f2-smoke]\n' >&2
      exit 2
      ;;
  esac
fi

case "$(rustc --version)" in
  "rustc 1.98.1 "*) ;;
  *)
    echo "run-publication.sh: rustc must be 1.98.1" >&2
    exit 1
    ;;
esac
case "$(cargo --version)" in
  "cargo 1.98.1 "*) ;;
  *)
    echo "run-publication.sh: cargo must be 1.98.1" >&2
    exit 1
    ;;
esac
[ "$(uname -s)" = "Linux" ] || {
  echo "run-publication.sh: only Linux is qualified" >&2
  exit 1
}
[ "$(uname -m)" = "x86_64" ] || {
  echo "run-publication.sh: only x86_64 is qualified" >&2
  exit 1
}

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

tmp_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
work="$(mktemp -d "$tmp_root/quervant-publication.XXXXXX")"
trap 'rm -rf -- "$work"' EXIT

mkdir "$work/fixture"
echo "== install pinned etcd fixture =="
install_out="$(bash tests/etcd/install-fixture.sh "$work/fixture")"
printf '%s\n' "$install_out"
etcd_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcd_bin=//p')"
etcdctl_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcdctl_bin=//p')"
[ -n "$etcd_bin" ] || {
  echo "run-publication.sh: missing etcd_bin" >&2
  exit 1
}
[ -n "$etcdctl_bin" ] || {
  echo "run-publication.sh: missing etcdctl_bin" >&2
  exit 1
}

echo "== resolve pinned vendored protoc =="
cargo fetch --locked
expected_protoc="$(python3 tests/etcd/protoc-path.py)"
if [ -n "${PROTOC:-}" ] && [ "$(realpath "$PROTOC")" != "$(realpath "$expected_protoc")" ]; then
  echo "run-publication.sh: ambient PROTOC is not the pinned vendored binary" >&2
  exit 1
fi
export PROTOC="$expected_protoc"
[ "$("$PROTOC" --version)" = "libprotoc 31.1" ] || {
  echo "run-publication.sh: unexpected protoc version" >&2
  exit 1
}

export QUERVANT_D02_ETCD_BIN="$etcd_bin"
export QUERVANT_D02_ETCDCTL_BIN="$etcdctl_bin"
export QUERVANT_D02_REAL_ETCD=1
export QUERVANT_D03_REAL_ETCD=1
export CARGO_TERM_COLOR=never
# The combined target's orchestration future needs an explicit bounded stack.
export RUST_MIN_STACK="${RUST_MIN_STACK:-33554432}"

echo "== etcd version =="
"$etcd_bin" --version

echo "== D04-P2/D04-I publication initialization (owned etcd + RustFS) =="
if [ "$mode" = "integration-smoke" ]; then
  bash tests/rustfs/run-d04.sh --publication-smoke
  echo "D04-I integration smoke passed"
elif [ "$mode" = "authority-smoke" ]; then
  bash tests/rustfs/run-d04.sh --authority-smoke
  echo "D05-E authority smoke passed"
elif [ "$mode" = "authority-rpc-smoke" ]; then
  bash tests/rustfs/run-d04.sh --authority-rpc-smoke
  echo "D05-E2 Authority RPC smoke passed"
elif [ "$mode" = "reader-smoke" ]; then
  bash tests/rustfs/run-d04.sh --reader-smoke
  echo "D05-C reader smoke passed"
elif [ "$mode" = "writer-smoke" ]; then
  bash tests/rustfs/run-d04.sh --writer-smoke
  echo "D05-F writer smoke passed"
elif [ "$mode" = "writer-f2-smoke" ]; then
  bash tests/rustfs/run-d04.sh --writer-f2-smoke
  echo "D05-F2 writer smoke passed"
else
  bash tests/rustfs/run-d04.sh --publication
  echo "D04-P2/D04-I/D05-C/D05-E/D05-F combined publication, reader and writer acceptance passed"
fi
