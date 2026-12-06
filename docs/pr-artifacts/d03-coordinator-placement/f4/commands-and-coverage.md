# D03-F4 commands and coverage

All commands ran at TESTED_F4 `60b6904182c2197134e8ccf72aa0643a983c4feb` (UTC 2026-12-06) with `PROTOC` from `tests/etcd/protoc-path.py`.

## Static and inventory

| Command | Result |
|---|---|
| `rustc -vV`; `cargo --version`; `cargo llvm-cov --version` | 1.98.1 / 1.98.1 / 0.9.1 |
| `python3 tests/toolchain/check_policy.py` | `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16` |
| protoc realpath equality and `--version` | PASS (`libprotoc 31.1`) |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings` | PASS |
| `RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps` | PASS |
| `bash -n tests/etcd/install-fixture.sh`; `bash -n tests/etcd/run.sh` | PASS |
| `python3 -m unittest discover -s tests/qa -p 'test_*.py' -v` | 108/108 PASS |
| `cargo test --locked -p quervant-distributed --lib -- --list` | 285 |
| `cargo test --locked -p quervant-distributed --test control_etcd -- --list` | 6 |
| `cargo test --locked -p quervant-distributed --test catalog_etcd -- --list` | 10 |

## Merged coverage

```bash
export CARGO_TARGET_DIR="$EVIDENCE/coverage-target-f4"
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
bash -c 'source tests/etcd/run.sh; validate_log "$1"' bash "$EVIDENCE/f4-d02-real.log"
cargo llvm-cov --locked -p quervant-distributed --all-features --test control_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
python3 tests/etcd/validate-control-log.py "$EVIDENCE/f4-d03-real.log"
cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$EVIDENCE/f4-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$EVIDENCE/f4-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json --output-path "$EVIDENCE/f4-coverage-lines.json"
```

| Artifact | SHA-256 |
|---|---|
| `f4-ordinary.log` | `d522eb51bd457af88261010a012aba750152345082c1a5de39c1d1f7f83c4791` |
| `f4-d02-real.log` | `81e70759e8c8a10e69b76c4716e93f93cb6a30927a484f8c95d2b5c28e7c070f` |
| `f4-d02-roster.log` | `d3f42fc2f3109b934004e3b64d0adb24c8708cc16a944f6758c776cdd18d448b` |
| `f4-d03-real.log` | `92c679b0477384ecfae07cf7a205a22be48419a9995ec9b8d4d37ff4976517cd` |
| `f4-d03-roster.log` | `6da652b618a062f00fb1f9d68ee6e236a3510a78f4a96373918219a753d85578` |
| `f4-coverage-summary.json` | `ff558554798dfb65066593529a5b9b3ee4531b03c5bd94dd85f979d810d999b0` |
| `f4-coverage-lines.json` | `7e1982881bd198d03d25430060e2f557a6bb44a1459b9165686edc5df4c39a8d` |

**`COVERAGE_PASS package=quervant-distributed lines=14161 covered=13315 percent=94.0258`**

Real results: D02 10 passed / 25 READY+REAP; D03 6 passed / 20 READY+REAP; both validators exact.
No threshold, dependency, feature or exclusion changed.
