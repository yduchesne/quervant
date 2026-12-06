# D03-F5 commands and coverage

UTC 2026-12-06 at TESTED_F5 `49e5d34cec4a5f701393b36eb6ac783c67ca3a1c`.

| Gate | Result |
|---|---|
| `rustc -vV` / `cargo --version` / `cargo llvm-cov --version` | 1.98.1 / 1.98.1 / 0.9.1 |
| `python3 tests/toolchain/check_policy.py` | PASS (16 manifests) |
| protoc path/version | PASS (`libprotoc 31.1`) |
| `cargo fmt --all -- --check` | PASS |
| Clippy all-targets/all-features `-D warnings` | PASS |
| rustdoc `-D warnings` | PASS |
| `bash -n` installer/runner | PASS |
| QA unittest | 108/108 PASS |
| `cargo test --lib -- --list` | 287 |
| `cargo test --test control_etcd -- --list` | 6 |
| `cargo test --test catalog_etcd -- --list` | 10 |

## Merged coverage

```bash
export CARGO_TARGET_DIR="$EVIDENCE/coverage-target-f5"
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
bash -c 'source tests/etcd/run.sh; validate_log "$1"' bash "$EVIDENCE/f5-d02-real.log"
cargo llvm-cov --locked -p quervant-distributed --all-features --test control_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
python3 tests/etcd/validate-control-log.py "$EVIDENCE/f5-d03-real.log"
cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$EVIDENCE/f5-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$EVIDENCE/f5-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json --output-path "$EVIDENCE/f5-coverage-lines.json"
```

| Artifact | SHA-256 |
|---|---|
| `f5-lib.log` | `87099832029353713641c417c381ededcf7ffd2a0bf638a0972ed831e91311f1` |
| `f5-real.log` | `ea87b7468fb2d7dc52bd77917c1e385c145e5735967b3e158b22325c6920740e` |
| `f5-ordinary.log` | `8524627896ad432e59340df38f7b8e816a56150bc368a4e00d47cdb6ed95fdf8` |
| `f5-d02-real.log` | `5dcc077a68a50852a5031661a324e5ff8e3ec1e98c917278e6cd347b55dd2d2d` |
| `f5-d02-roster.log` | `d3f42fc2f3109b934004e3b64d0adb24c8708cc16a944f6758c776cdd18d448b` |
| `f5-d03-real.log` | `8dad7270f353e86663777493fdd41065b9c8b2fc77c76c2440982298fb8b0244` |
| `f5-d03-roster.log` | `6da652b618a062f00fb1f9d68ee6e236a3510a78f4a96373918219a753d85578` |
| `f5-coverage-summary.json` | `d1273439a7ed591a6dfac6440cce1176d3c66b72c29490b6263e6302dfbee785` |
| `f5-coverage-lines.json` | `70769187cbc415ecf42e5d9dcfc5a838655989fee73e8b1c9bcd908ef55b3349` |

**`COVERAGE_PASS package=quervant-distributed lines=14161 covered=13320 percent=94.0612`**

Real: D02 10 passed / 25; D03 6 passed / 20; validators exact. No threshold or exclusion changed.
