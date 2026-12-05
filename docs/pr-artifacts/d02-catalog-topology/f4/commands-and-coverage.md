# D02-F4 commands and coverage

## Focused (red then green)

```bash
# RED (before the successor fix), both reported InvalidInput vs LimitExceeded
cargo test --locked -p quervant-distributed --test catalog_contract contract_identities_are_typed_and_validated -- --exact
cargo test --locked -p quervant-distributed --lib d02_f4_u02
# GREEN
cargo test --locked -p quervant-distributed --test catalog_contract contract_identities_are_typed_and_validated -- --exact
cargo test --locked -p quervant-distributed --lib d02_f4_u02
cargo test --locked -p quervant-distributed --lib d02_f3_u04f
cargo test --locked -p quervant-distributed --lib            # 202 tests
cargo test --locked -p quervant-distributed --test catalog_etcd d02_r02_ -- --ignored --test-threads=1
cargo test --locked -p quervant-distributed --test catalog_etcd d02_r05_ -- --ignored --test-threads=1   # + focused order check
cargo test --locked -p quervant-distributed --test catalog_etcd d02_r08_ -- --ignored --test-threads=1
```

`F4_R05_FOCUS_PASS parents=1 children=2` for the focused R05 log.

## Q1/Q2

fmt, affected Clippy (`-D warnings`), docs (`-D warnings`), shell syntax,
`python3 -m unittest discover -s tests/qa` (102), and
`python3 tests/toolchain/check_policy.py` all pass. Production diff is the single
`checked_next` change; dependency manifests/locks are untouched.

## Q3 — single merged group (fresh owned target)

```bash
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1
bash -c 'source tests/etcd/run.sh; validate_log "$1"' bash <real.log>
cargo llvm-cov report --workspace --locked --json --summary-only --output-path <summary.json>
python3 tests/qa/check_coverage.py --root "$PWD" --report <summary.json> --package quervant-distributed
```

- Ordinary: 202 lib, 6 catalog_contract, 17 rpc_contract, 32 rpc_process (+1 D01
  ignored child entry), 0 passed / 10 ignored catalog_etcd.
- Real: 10/10 parents, 25 READY, 25 REAP, 10 REAL_PASS, validator PASS.
- `COVERAGE_PASS package=quervant-distributed lines=9859 covered=9358 percent=94.92`.

## Identity

- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d`; `START` = `a3660e147d4d0fb3a3f184bb63a1290317c1486b`
- `TESTED_F4` = `0fe325c31a233604f0b504dbda45d39051bcbd2a`, tree `f1dff531e8f15b5937cff17a2eb8ce9097009cd9`
- Changed paths vs START: `catalog/types.rs` (the one method), `catalog/tests.rs`,
  `tests/catalog_contract.rs`, `tests/catalog_etcd.rs` — the F4 allowlist.
