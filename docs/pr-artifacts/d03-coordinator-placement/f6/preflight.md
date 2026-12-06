# D03-F6 preflight

- Historical product BASE: `8d8e395581fbaaf11b07a1f5c00bd6339a163665`.
- Current main / PR_BASE: `f2c5a2440bb37a7f68785379e8641302861a0ee5`; guide blob `6b0224e004fb5cede4fce6e6ba6f48a2c466313a`.
- F5 START: `3e6ce6de108b2e9db269187ed148c33a78861760` (tree `1aefb851…`).
- Stated handoff: `5119de0a7a404914bb5911aa46c351f6f3c55615`.
- Effective handoff: `b0103c83963696c3bdb97acdabf7fc54e189502e`, a same-branch test-only descendant of the stated handoff (6 review commits touching only `control/tests.rs` and `control_etcd.rs`).
- TESTED_F6: `51652d5f8d8b2ccb9af7de9b96911b7e54af7dc2` (tree `b35390f3bc9e0fb8499223a82245d0061a6ffe2a`, parent `b0103c8`).
- Approved plan: blob `88f6660ffdac976161eedda77fe47a3dd54cad89`; manifest `8c78692389a6271a4e0e85856680ca0c3044d2a347d037138aa6ff3badd0ce84` (220).
- Toolchain: 1.98.1, cargo-llvm-cov 0.9.1, `libprotoc 31.1`; etcd 3.6.17 archive `5c6365e0…0909c`, binary `b185e71f…cf8c8`.
- Foreign untracked `f2-ci-status.txt` SHA-256 `c286db99…e7c7`; untouched.
- Source delta F5 START→TESTED: three test files; production frozen.
- Inventory: 85 prior D03 functions retained; 302 library tests; D03 real 6; D02 real 10; QA 108.
