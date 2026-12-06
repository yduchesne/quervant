# D03-F5 preflight

- BASE: `8d8e395581fbaaf11b07a1f5c00bd6339a163665`.
- F5 START / prior FINAL_F4: `561c3a33efff59e1ed9c19189311f9a074c1ac17` (tree `38b49602c1974f7c6210e38399e65015b8f06f66`).
- TESTED_F5: `49e5d34cec4a5f701393b36eb6ac783c67ca3a1c` (tree `f6f336ee518afb8ba93e974063a632c0320721d4`, parent `dd3a5b3378cc7857b4f9fa06b95e47386c562cce`).
- Approved F5 plan copy: SHA-256 `42902eea6e8425c2cd1e40f8763f0238960992393db18ca1b927195468850f8b`, byte-identical to source.
- Toolchain: rustc/cargo `1.98.1`, cargo-llvm-cov `0.9.1`, Python `3.12.3`, vendored `libprotoc 31.1`.
- Pinned fixture: official etcd `3.6.17` archive SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`; binary SHA-256 `b185e71ff67f3f35661fea57967bca11225b3e6268288fccae0cf5d23aecf8c8`.
- Foreign untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` SHA-256 `c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7`; untouched.
- Source delta START→TESTED_F5: `src/control/tests.rs`, `tests/control/fixture.rs`, `tests/control_etcd.rs`, `tests/control/proxy.rs`, and the factual D03 qualification paragraph. Production modules are byte-identical to START.
- Inventory: START 83 D03 functions retained; current 85 D03 functions; library 287 tests (285 prior + 2 F5 ownership); D03 real 6; D02 real 10; QA 108.
- Objective ledger: `/tmp/quervant-d03f5/case-manifest.txt` and `case-ledger.tsv` (152 cases), checker `D03_F5_LEDGER_PASS cases=152`.
- Focus logs: `f5-lib.log` (287 pass), `f5-real.log` (six parents), coverage group below.
