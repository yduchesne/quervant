# D02 coverage inventory (local merged group)

Two disjoint instrumented invocations on the same candidate/profile set, then a single
report:

1. `cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report`
2. `cargo llvm-cov -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1`
3. `cargo llvm-cov report --workspace --locked --json --summary-only`
4. `python3 tests/qa/check_coverage.py --root "$PWD" --report <json> --package quervant-distributed`

Result: `COVERAGE_PASS package=quervant-distributed lines=9612 covered=9046 percent=94.1115`.

Per catalog file (lines covered/total):

| File | Lines |
|---|---|
| `catalog/store.rs` | 1134/1218 (93.1%) |
| `catalog/etcd.rs` | 349/369 (94.6%) |
| `catalog/codec.rs` | 342/352 (97.2%) |
| `catalog/types.rs` | 318/404 (78.7%) |
| `catalog/schema.rs` | 157/207 (75.8%) |
| `catalog/kv.rs` | 83/95 (87.4%) |
| `catalog/selection.rs` | 38/55 (69.1%) |

Distributed aggregate 94.11% satisfies the ≥85% package floor. The workspace floor is
owned by hosted CI (`cargo llvm-cov --workspace … --fail-under-lines 85`); local scope is
the affected package only.
