# D02-F2 coverage inventory

One merged group at `TESTED_F2` = `0358fb54ab6d21045b16c04a3392999230cdd5dc` (tree `0def0dd90fa38b2778e367195da6ab5f440b3a02`), fresh owned
`CARGO_TARGET_DIR`, no reuse of F1 profiles:

1. `cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report`
   → ordinary: 185 lib, 6 catalog_contract, 17 rpc_contract, 32 rpc_process (+1 D01
   ignored child entry), 0 passed/10 ignored catalog_etcd.
2. `cargo llvm-cov -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never`
   → 10/10 real parents, 25 READY + 25 REAP, `validate_log` → `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.
3. `cargo llvm-cov report --workspace --locked --json --summary-only` →
   `COVERAGE_PASS package=quervant-distributed lines=9855 covered=9322 percent=94.59`.

Floor: Distributed ≥85% line coverage from integer counts (actual 94.59%).
Workspace floor is owned by hosted CI. No exclusion or threshold was changed.
