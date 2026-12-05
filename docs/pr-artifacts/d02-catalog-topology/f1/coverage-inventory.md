# D02-F1 coverage inventory

Merged local group on TESTED_F1 (fresh owned profile set):

1. `cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report`
2. `cargo llvm-cov -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1`
3. `cargo llvm-cov report --workspace --locked --json --summary-only`

`COVERAGE_PASS package=quervant-distributed lines=9843 covered=9290 percent=94.3818`.

Ordinary run: 174/6/0-of-10/17/32 passed. Real run: 10 passed.
Workspace floor is owned by hosted CI.
