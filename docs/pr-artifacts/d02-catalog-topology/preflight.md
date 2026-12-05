# D02 preflight (P0)

- Repository: `yduchesne/quervant`
- Branch: `dev/distributed-d02-catalog-topology` (created once from verified `main`).
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d` = `origin/main` = PR #148 `mergeCommit`.
- PR #148 state: **MERGED** at 2026-12-05T03:12:10Z; merge parents `[42cee207…, b78133fa…]`
  (true merge of pre-D01 main and the accepted D01 head; source-exact, M02).
- PR #148 hosted: run `47469221263` at head `b78133fa…` = success; `scope`, `workspace`,
  `rustfs`, `benchmark-adapter-contract`, `python-benchmark-framework`, and the required
  `rust` aggregator all SUCCESS. Post-merge `main` push run `47471910059` was in progress
  at inspection (non-blocking).
- D02 runtime at BASE: absent (no `catalog` module, no etcd dependency, no `tests/etcd`).
- Toolchain: rustc/cargo **1.98.1**; Python **3.12.3**; cargo-llvm-cov **0.9.1**;
  Linux x86_64; disk 44%.
- Reused core APIs verified in source: `Schema::{new,fields,primary_timestamp}`,
  `SegmentLimits::{new,with_max_*}`, `CodecSchema::{from_contract,encode,decode,field}`,
  `AnalyzerRegistry::builtin`, `SchemaAnalyzerBindings::resolve`,
  `DocumentKey::{new,as_str}` (1..=1024 bytes).
- Reused D01 API verified: `ClientTlsMaterial::new` + crate-private `client_tls_config`.
- Pre-existing untracked foreign artifact `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`
  was left untouched and never staged (M01 resolution: known, intentionally-excluded file).
