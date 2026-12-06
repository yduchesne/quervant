# D03-F4 preflight

- BASE: `8d8e395581fbaaf11b07a1f5c00bd6339a163665`.
- F3 START / F4 START: `58915e2ad5e378f3f44f12b683eefb309005ef52` (tree `dc55900c88759d425a506f41d96c750253388b1a`).
- TESTED_F4: `60b6904182c2197134e8ccf72aa0643a983c4feb` (tree `ea21d44d796091b56b7b4bd5744d679580ba5c98`, parent `fb8455a8d19f29b2ddbdda819d4530c0743e5cd8`).
- Approved F4 plan copy: SHA-256 `e363b0e9dbc61a4b76cbfd5f839c2431533dc6716eeb64a99e502d2f68390e42`, byte-identical to the source.
- Toolchain: rustc/cargo `1.98.1`, cargo-llvm-cov `0.9.1`, Python `3.12.3`, vendored `libprotoc 31.1`.
- Pinned fixture: official etcd `3.6.17`; archive SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`; installed binary SHA-256 `b185e71ff67f3f35661fea57967bca11225b3e6268288fccae0cf5d23aecf8c8`.
- Foreign untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` SHA-256 `c286db999aeaf3943fdb3f731cf823a9336eedc79311fa77254a66976ea3e7c7`; untouched and never staged.
- `git diff START..TESTED_F4` contains exactly three test files: `src/control/tests.rs`, `tests/control/fixture.rs`, `tests/control_etcd.rs`. No production, manifest, lock, toolchain, PKI, CI, runner, validator, QA, README/roadmap or historical evidence change.
- F4 restored the three removed F2 registrations: `d03_f2_u02_all_deadline_boundaries`, `d03_f2_u03_owned_cancellation_and_trace`, `d03_f2_u04_record_context_and_pruning`; helpers `replace_schema_index1` and `report_ready_for` restored with them.
- Inventory: **285** library tests, **6** ignored D03 real, **10** ignored D02 real, **108** QA. D03 function source count **80**; union of TESTED_F2 (65), START (76) and F4 additions is non-decreasing.
- Focused evidence: 285/285 library pass; six real parents pass; static gates clean.
