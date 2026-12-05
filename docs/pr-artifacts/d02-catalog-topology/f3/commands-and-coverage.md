# D02-F3 commands and coverage

## Focused (executed)

```bash
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
bash -n tests/etcd/install-fixture.sh; bash -n tests/etcd/run.sh
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v      # 102 tests, OK
cargo test --locked -p quervant-distributed --lib               # 201 tests, OK
cargo test --locked -p quervant-distributed --lib d02_f3_u      # 16 tests, OK
cargo test --locked -p quervant-distributed --test catalog_contract   # 6, OK
cargo test --locked -p quervant-distributed --test catalog_etcd --no-run
# one parent at a time, 25 READY / 25 REAP / 10 PASS (see real-etcd-receipts.md)
cargo test --locked -p quervant-distributed --test catalog_etcd d02_rNN_ -- --ignored --test-threads=1 --nocapture --color never
```

## Withheld

The single merged affected-package coverage group (Q3) — `cargo llvm-cov` ordinary +
real invocations plus the roster validator — was **not run**, because the §6 readiness
predicate requires every mandatory subcase to be implemented and the U04f schema-cap
oracle is blocked (M19). Running it would repeat the F1/F2 pattern of qualifying an
incomplete candidate.

Latest observed Distributed line coverage from the previous (F2) merged group was
9322/9855 = 94.59%; it is **not** F3 evidence and is not claimed as such.

## Source identity

- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d`
- `START` = `546e915299f0e54d0e97762abf67e137c0e9fc48`
- `TESTED_F3` = `660fac4a258f5fd01d4a9178a617bf74395939ab`, tree `e712071de5d717f431761fd44af097e183a57983`
- Changed paths: `catalog/tests.rs`, `tests/catalog/fixture.rs`,
  `tests/catalog/pki.rs`, `tests/catalog_etcd.rs` (allowlist only).
- Production/CI/dependency inputs: byte-identical to START.
