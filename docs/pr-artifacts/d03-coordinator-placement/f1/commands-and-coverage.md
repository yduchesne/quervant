# D03-F1 commands and coverage

TESTED_F1: `267d8e7ee0941360091aac8a1016b27b3219f8a7` (tree `714af58ffde6460ca11554bbf0c8e5591e64c8d0`).

## Gates

```bash
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
python3 tests/toolchain/check_policy.py
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
cargo test --locked -p quervant-distributed --lib
```

Results: formatting clean; Clippy clean; rustdoc clean; toolchain policy pass;
QA 108 passed; library **256 passed** (242 prior + 14 F-U).

## Real acceptance

`bash tests/etcd/run.sh` equivalent: focused D02 and D03 ignored suites plus the
unchanged validators. D02 `10/25`; D03 `6/20`; both validator exits 0.

## Merged affected-package coverage

One fresh owned target/profile group, same compiler and pinned etcd binaries:

```bash
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov … --test catalog_etcd … -- --ignored --test-threads=1
cargo llvm-cov … --test control_etcd … -- --ignored --test-threads=1
cargo llvm-cov report --workspace --locked --json --summary-only
python3 tests/qa/check_coverage.py --root "/home/yduchesne/Dev/Github/yduchesne/quervant" --report … --package quervant-distributed
```

Actual: `COVERAGE_PASS package=quervant-distributed lines=14121 covered=13215 percent=93.5840`.
Per-file line coverage: backend 92.60%, codec 87.67%, driver 90.46%, etcd 85.86%,
scheduler 90.78%, store 93.04%, types 78.56%. No exclusion or threshold change.
The real D02 run passed 10/10 in 23.49 s; the real D03 run passed 6/6 in 97.34 s.
