# D03-F6 commands and coverage

UTC 2026-12-06 at TESTED_F6 `62ec9005a7512dbc9d89702343bcfc4d0c953862`.

| Gate | Result |
|---|---|
| toolchain policy | PASS (16 manifests, 1.98.1) |
| protoc path/version | PASS (`libprotoc 31.1`) |
| `cargo fmt --all -- --check` | PASS |
| Clippy all-targets/all-features `-D warnings` | PASS |
| rustdoc `-D warnings` | PASS |
| `bash -n` installer/runner | PASS |
| QA unittest | 108/108 |
| `cargo test --lib -- --list` | 287 |
| D03 real list | 6 |
| D02 real list | 10 |

## Merged coverage

```bash
export CARGO_TARGET_DIR="$EVIDENCE/coverage-target-f6"
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
bash -c 'source tests/etcd/run.sh; validate_log "$1"' bash "$EVIDENCE/f6-d02-real.log"
cargo llvm-cov --locked -p quervant-distributed --all-features --test control_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
python3 tests/etcd/validate-control-log.py "$EVIDENCE/f6-d03-real.log"
cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$EVIDENCE/f6-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$EVIDENCE/f6-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json --output-path "$EVIDENCE/f6-coverage-lines.json"
```

| Artifact | SHA-256 |
|---|---|
| `f6-lib.log` | `b77b070e…a00c` |
| `f6-real.log` | `05c82d61…8b519` |
| `f6-ordinary.log` | `0c77964f…6573ed` |
| `f6-d02-real.log` | `9d27a05b…6fcf86` |
| `f6-d03-real.log` | `1d7ecf16…04f08e3` |
| `f6-coverage-summary.json` | `d1273439…dfbee785` |
| `f6-coverage-lines.json` | `dc2faabe…c61df7c` |

**`COVERAGE_PASS package=quervant-distributed lines=14161 covered=13320 percent=94.0612`**

D02 10 passed / 25; D03 6 passed / 20; validators exact.
