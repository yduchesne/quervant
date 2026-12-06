#!/usr/bin/env bash
# Run all Distributed Rust test suites (ordinary and real etcd).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
if [ "$#" -ne 0 ]; then
  echo "run.sh takes no arguments" >&2
  exit 2
fi
cargo fetch --locked
export PROTOC="$(python3 tests/etcd/protoc-path.py)"
cargo test --locked -p quervant-distributed --all-targets --all-features
bash tests/etcd/run.sh
