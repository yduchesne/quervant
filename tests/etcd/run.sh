#!/usr/bin/env bash
# Authoritative local/hosted entry for the D02 real-etcd acceptance suite
# (D02 §9.3). Installs the pinned etcd binary into an owned temporary
# directory, exports the fixture environment and runs exactly the ten real
# catalog parent tests serially.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

tmp_root="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
work="$(mktemp -d "$tmp_root/quervant-d02-etcd.XXXXXX")"

cleanup() {
  # Remove only the owned fixture directory.
  rm -rf "$work"
}
trap cleanup EXIT

echo "== install pinned etcd fixture =="
install_out="$(bash tests/etcd/install-fixture.sh "$work/fixture")"
printf '%s\n' "$install_out"
etcd_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcd_bin=//p')"
etcdctl_bin="$(printf '%s\n' "$install_out" | sed -n 's/^etcdctl_bin=//p')"
[ -n "$etcd_bin" ] || { echo "missing etcd_bin" >&2; exit 1; }
[ -n "$etcdctl_bin" ] || { echo "missing etcdctl_bin" >&2; exit 1; }

echo "== resolve pinned vendored protoc =="
cargo fetch --locked
if [ -z "${PROTOC:-}" ]; then
  PROTOC="$(python3 tests/etcd/protoc-path.py)"
  export PROTOC
fi
"$PROTOC" --version

export QUERVANT_D02_ETCD_BIN="$etcd_bin"
export QUERVANT_D02_ETCDCTL_BIN="$etcdctl_bin"
export QUERVANT_D02_REAL_ETCD=1

echo "== etcd version =="
"$etcd_bin" --version

echo "== D02 real catalog acceptance (10 parents) =="
cargo test --locked -p quervant-distributed --test catalog_etcd \
  -- --ignored --test-threads=1 --nocapture
