# D03-F3 commands and coverage

All commands ran locally at TESTED_F3 `86f1309be8aff6aab5f7619169d678d04cdcdc98` with
`PROTOC` resolved by `tests/etcd/protoc-path.py`. Logs are external under the owned
F3 evidence directory; no raw logs or secrets are committed.

## Static and inventory

| UTC (2026-12-06) | Command | Status |
|---|---|---|
| 01:53Z | `rustc -vV`; `cargo --version`; `cargo llvm-cov --version` | PASS (1.98.1 / 1.98.1 / 0.9.1) |
| 01:53Z | `python3 tests/toolchain/check_policy.py` | `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16` |
| 01:53Z | `test "$(realpath "$PROTOC")" = "$(realpath "$(python3 tests/etcd/protoc-path.py)")"`; `"$PROTOC" --version` | PASS (`libprotoc 31.1`) |
| 01:53Z | `cargo fmt --all -- --check` | PASS |
| 01:53Z | `cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings` | PASS |
| 01:53Z | `RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps` | PASS |
| 01:53Z | `bash -n tests/etcd/install-fixture.sh`; `bash -n tests/etcd/run.sh` | PASS |
| 01:53Z | `python3 -m unittest discover -s tests/qa -p 'test_*.py' -v` | 108/108 PASS |
| 01:53Z | `cargo test --locked -p quervant-distributed --lib -- --list` | 278 registered |
| 01:53Z | `cargo test --locked -p quervant-distributed --lib` | 278/278 PASS |
| 01:53Z | `cargo test --locked -p quervant-distributed --test control_etcd -- --list` | 6 registered (all ignored by default) |
| 01:53Z | `cargo test --locked -p quervant-distributed --test catalog_etcd -- --list` | 10 registered (all ignored by default) |

The 278 library registrations are the prior 267 plus 11 new `d03_f3_*` tests.
No new ordinary test is ignored.

## Merged affected-package coverage

```bash
export CARGO_TARGET_DIR="$EVIDENCE/coverage-target-f3"
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
bash -c 'source tests/etcd/run.sh; validate_log "$1"' bash "$EVIDENCE/f3-d02-real.log"
cargo llvm-cov --locked -p quervant-distributed --all-features --test control_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
python3 tests/etcd/validate-control-log.py "$EVIDENCE/f3-d03-real.log"
cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$EVIDENCE/f3-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$EVIDENCE/f3-coverage-summary.json" --package quervant-distributed
cargo llvm-cov report --workspace --locked --json --output-path "$EVIDENCE/f3-coverage-lines.json"
```

| Artifact | SHA-256 | Result |
|---|---|---|
| `f3-ordinary.log` | `f12854ba65ed59689a8c4ef44f77c2896e67af21d9602d80444849b46a3e7da9` | success |
| `f3-d02-real.log` | `4507eff270b8a7020e2f1102f1826c331023c2479c1884d6b267b66fe2772549` | 10 passed |
| `f3-d02-roster.log` | `d3f42fc2f3109b934004e3b64d0adb24c8708cc16a944f6758c776cdd18d448b` | `D02_REAL_ETCD_GATE_PASS parents=10 children=25` |
| `f3-d03-real.log` | `4a7009aca675056b99a66cf7116dbe204309220673be6136cb37eb4edf6f3632` | 6 passed |
| `f3-d03-roster.log` | `6da652b618a062f00fb1f9d68ee6e236a3510a78f4a96373918219a753d85578` | `D03_REAL_ETCD_GATE_PASS parents=6 members=20` |
| `f3-coverage-summary.json` | `dcb3ff4d7af211dfe72fe80337cb28730aceaee1e930316d6688dcfaaec288ef` | summary |
| `f3-coverage-lines.json` | `b344039d3e15356f77c3206ab332aee10742388408d22903c3c6bc93c8575e7a` | lines |

**`COVERAGE_PASS package=quervant-distributed lines=14161 covered=13299 percent=93.9129`**

All six D03 parents and all ten D02 parents executed in the same merged profile group.
Coverage replaces a separate ordinary rerun; no threshold was changed.
