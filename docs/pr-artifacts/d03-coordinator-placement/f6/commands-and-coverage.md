# D03-F6 commands and coverage

UTC 2026-12-06 at TESTED_F6 `2e9b4e6808def181916ea0d5f450e3614428830a`.

| Gate | Result |
|---|---|
| toolchain policy | PASS (16 manifests, 1.98.1) |
| protoc path/version | PASS (`libprotoc 31.1`) |
| fmt / Clippy `-D warnings` / rustdoc / shell | PASS |
| QA unittest | 108/108 |
| library tests | 290 |
| D03 real list / D02 real list | 6 / 10 |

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
| `f6-lib.log` | `ce9e490dc8404b6ca1726d3dea57397adc542558c6653965832eff1bab65fc03` |
| `f6-real.log` | `287684b0966139489d3bbfd06adea495a3198dac704ba4a63efeacb61d607a7b` |
| `f6-ordinary.log` | `6fdc5cb42f5563d0de5703ce61a03465fa1779af0b28200ffbf4743828cfa22d` |
| `f6-d02-real.log` | `2df05035367f7efaf5e7a168e4f61a079fb97bc7c27f06f4ed40d161d4e0f54a` |
| `f6-d03-real.log` | `4b904e2de58217e8d54a4941b77173a91c9e5e443aa85f0c1d150541775915c6` |
| `f6-coverage-summary.json` | `59a23d28b9798dd7a592de97c357023ea0c2147f47fdacd3c23ba9eb47c578fb` |
| `f6-coverage-lines.json` | `41f8d4b59cd55a6668be76be14de3d162a032ea44bc61fa1a07194160f2bf712` |

**`COVERAGE_PASS package=quervant-distributed lines=14161 covered=13328 percent=94.1176`**

D02 10 passed / 25; D03 6 passed / 20; validators exact.
