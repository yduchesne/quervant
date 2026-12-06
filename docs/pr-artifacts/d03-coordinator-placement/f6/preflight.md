# D03-F6 preflight

- Historical product BASE: `8d8e395581fbaaf11b07a1f5c00bd6339a163665`.
- Current main / qualification PR_BASE: `f2c5a2440bb37a7f68785379e8641302861a0ee5` (tree `14062fd5…`); guide blob `6b0224e004fb5cede4fce6e6ba6f48a2c466313a`.
- F6 START / prior FINAL_F5: `3e6ce6de108b2e9db269187ed148c33a78861760` (tree `1aefb851…`).
- TESTED_F6: `62ec9005a7512dbc9d89702343bcfc4d0c953862` (tree `2d3312d8…`, parent `5bd0e030…`).
- Approved F6 plan copy SHA-256: `d3c3b4d15d4359a3d41de7f32cf09f7caac1ee2a29d6d6da56f9f327b1d144b6`.
- Fixed manifest SHA-256: `8c78692389a6271a4e0e85856680ca0c3044d2a347d037138aa6ff3badd0ce84` (220 IDs); checker `D03_F6_LEDGER_PASS cases=220`.
- Toolchain: rustc/cargo 1.98.1, cargo-llvm-cov 0.9.1, Python 3.12.3, `libprotoc 31.1`.
- Fixture: official etcd 3.6.17 archive `5c6365e0…0909c`; binary `b185e71f…cf8c8`.
- Foreign untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` SHA-256 `c286db99…e7c7`; untouched.
- Source delta START→TESTED_F6: four test files and the factual qualification paragraph; production modules byte-identical.
- Inventory: 85 prior D03 functions retained; 287 library tests; D03 real 6; D02 real 10; QA 108.
- Prior F5 tests and assertions retained; F6 adds typed/owned fixture safety, exact real scopes/deltas and isolated guard discriminators.
