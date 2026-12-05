# D03 commands and coverage

All commands were run at `TESTED_D03 =
55808edf9a01c82eca9b7aafc7920f10ddd072f2`.

## Static and ordinary gates

```bash
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
python3 tests/toolchain/check_policy.py
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
cargo test --locked -p quervant-distributed --lib
```

Results:

- formatting clean;
- warnings-denied Clippy clean for the affected package/all targets/all features;
- rustdoc warnings-denied clean;
- toolchain policy `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16`;
- QA **108 passed** (102 preserved + 6 D03);
- library **242 passed** (202 preserved + 40 D03), repeated three times with the
  same result.

## Real service acceptance

```bash
bash tests/etcd/run.sh
```

Run repeatedly on the final tree. Every run exited `0` and printed:

```
D02_REAL_ETCD_GATE_PASS parents=10 children=25
D03_REAL_ETCD_GATE_PASS parents=6 members=20
```

The D02 suite and validator are unchanged. The D03 command is appended after the
D02 validation inside the existing required `etcd-catalog` job; no workflow,
classifier, aggregator, installer or job identity changed.

## Merged affected-package coverage

A fresh owned target directory (`/tmp/d03-final-cov`) was used. Ordinary
all-targets/all-features tests, the D02 real parents, and the D03 real parents
were all executed under the same coverage profile group:

```bash
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1
cargo llvm-cov --locked -p quervant-distributed --all-features --test control_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1
cargo llvm-cov report --workspace --locked --json --summary-only --output-path /tmp/d03-final-cov.json
python3 tests/qa/check_coverage.py --root "$PWD" --report /tmp/d03-final-cov.json --package quervant-distributed
```

Actual result:

```
COVERAGE_PASS package=quervant-distributed lines=13919 covered=12874 percent=92.4923
```

The real runs under coverage passed (D02: 10 passed / 21.61 s; D03: 6 passed /
98.42 s). Control-module line coverage from the same report:

| File | Line coverage |
|---|---|
| `control/backend.rs` | 88.64% |
| `control/codec.rs` | 87.21% |
| `control/driver.rs` | 80.61% |
| `control/etcd.rs` | 84.70% |
| `control/scheduler.rs` | 87.74% |
| `control/store.rs` | 92.24% |
| `control/types.rs` | 75.44% |
| **package aggregate** | **92.4923%** |

The package aggregate exceeds the existing >=85% floor. No coverage exclusion,
threshold change or lint suppression was added. Hosted CI still owns the broad
workspace + Distributed floors independently; this local merged group supplements
rather than replaces them.

## Stability repetitions

- `d03_r04` alone: 5/5 pass (42.6–43.9 s each).
- Full `tests/etcd/run.sh`: multiple complete runs pass, including after the
  telemetry and test-matrix expansion.
- Instrumented `control_etcd` under coverage: repeated runs pass.
- Library suite: 3/3 pass in parallel, 242 tests each.
