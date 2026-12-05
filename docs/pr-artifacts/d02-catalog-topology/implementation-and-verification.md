# D02 implementation and verification

- `TESTED_D02` = `56e9492205b0e634c3e87057e7d20f46e25cb797`
- `TESTED_TREE` = `3eaffdaf44c15385389def07a0f79ce05164d04a`
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d`

## Delta (all within the §2.1 allowlist)

Production: `crates/quervant-distributed/src/catalog/{mod,types,schema,codec,kv,store,etcd,selection,tests}.rs`,
`src/lib.rs` (`pub mod catalog;` + accurate status doc). Build: `Cargo.toml` (one pinned
`etcd-client` dependency), `Cargo.lock` (purely additive: one new package `etcd-client 0.20.0`).
Tests: `tests/catalog_contract.rs`, `tests/catalog_etcd.rs`, `tests/catalog/{fixture,pki}.rs`.
Harness: `tests/etcd/{protoc-path.py,install-fixture.sh,run.sh}`.
QA: `tests/qa/{check_gate,test_gate,test_workflow,test_classifier}.py`, `.github/workflows/ci.yml`.
Docs: this directory, `docs/distributed/D02-CATALOG-TOPOLOGY.md`, `docs/QA_EXECUTION_POLICY.md`,
`docs/TESTING.md`, `docs/distributed/ROADMAP.md`, `README.md`.

## Verified at TESTED_D02

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy -p quervant-distributed --all-targets --all-features -D warnings` | PASS |
| `RUSTDOCFLAGS=-D warnings cargo doc -p quervant-distributed --all-features` | PASS |
| `cargo test -p quervant-distributed` (all features) | lib 164, catalog_contract 6, rpc_contract 17, rpc_process 32 (+1 D01 ignored), catalog_etcd 10 ignored |
| `bash tests/etcd/run.sh` (real etcd 3.6.17) | **10/10 PASS** (R01–R10) |
| `python3 -m unittest discover -s tests/qa` | **95 PASS** |
| Merged local coverage (`quervant-distributed`) | **9046/9612 = 94.11%** ≥ 85% |
| Frozen paths (`core`, `objectstore`, root `Cargo.toml`, `.cargo`, toolchain, `install.sh`,
  D01 `rpc`/`service`/`proto`/`build.rs`/RPC tests, `classify.py`, comparative workflow) | unchanged |
| Core/objectstore dependency graphs (normalized) | identical to BASE |
| Whole-PR classification (synthetic merge) | `scope=FULL`, reason `OTHER_PATHS`, complete delta |

## Not claimed

No multi-member quorum/HA, no leader fencing, no placement, no writer grant, no shard
publication, no physical deletion, no ObjectStore interaction, no performance/benchmark
claim, no DR-002 solution, no index-set authorization.
