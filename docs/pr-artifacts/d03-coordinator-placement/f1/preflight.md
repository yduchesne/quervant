# D03-F1 preflight

- Repository: `yduchesne/quervant`; branch `dev/distributed-d03-coordinator-placement`.
- PR #150: OPEN, draft, unmerged; base `8d8e395581fbaaf11b07a1f5c00bd6339a163665`.
- F1 START: `0af5da52fec82351b241489b2e7a3b269e8008e3` (tree `0c3dde3dc3a07ebfbce232250c65067bf9003cc1`).
- TESTED_F1: `267d8e7ee0941360091aac8a1016b27b3219f8a7` (tree `714af58ffde6460ca11554bbf0c8e5591e64c8d0`).
- Tested synthetic merge fixture: `2d22331ef77595031cc5dcd2f5a3ebef5590fe31`, parents `[BASE, TESTED_F1]`, tree equal to TESTED_F1.
- Approved fixup plan copy: `DETAILED_FIXUP_PLAN.md`, SHA-256
  `759e3107c62f6ae5d1a304d6dc79dacc740ce22db4d0062f8146d8d7e4c9ff5b`
  (source and normalized copy are byte-identical; no whitespace change was needed).
- Toolchain: rustc/cargo `1.98.1`, cargo-llvm-cov `0.9.1`, Python `3.12.3`,
  vendored `libprotoc 31.1`.
- Pinned fixture: official etcd `3.6.17`, archive size `25282039`, SHA-256
  `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`.
- The only foreign untracked path is
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` with the recorded
  SHA-256 `c286db99...e7c7`; it was left untouched and never staged.
- `quervant-core`, `quervant-objectstore`, `quervant-distributed` default and
  all-feature dependency graphs are byte-identical to the P0 captures.
