# D03-F6 closeout preflight

> **HISTORICAL RECEIPTS — NOT CURRENT QUALIFICATION.** The figures and local receipts below apply only to the previous TESTED_F6_CLOSEOUT `aceae7831278cb9be0be5d7048855b276b68d68b`. The new reviewer-authored source checkpoint is `f561bdde3289c8f0be2109ba46d8017805c84d4d`. Its local and hosted qualification is pending; do not infer readiness H or reuse the prior run as same-head acceptance. The reviewer cannot access the agent's local log bytes or run Rust/etcd in this environment. The original F6 plan and 220-case inventory are unchanged.

- OLD_BASE: `8d8e395581fbaaf11b07a1f5c00bd6339a163665`.
- F5_START: `3e6ce6de108b2e9db269187ed148c33a78861760` (tree `1aefb851…`).
- PR_BASE / actual main: `f2c5a2440bb37a7f68785379e8641302861a0ee5`; guide blob `6b0224e004fb5cede4fce6e6ba6f48a2c466313a`.
- Prior remote START: `1b083ab86c8c5df651d22e359f89d6fdc3858a11` (tree `68690cc7…`).
- OLD_TESTED: `51652d5f8d8b2ccb9af7de9b96911b7e54af7dc2` (tree `b35390f3…`).
- new TESTED_F6_CLOSEOUT: `aceae7831278cb9be0be5d7048855b276b68d68b` (tree `222b76595e0b27e02285f7ce383117fe14941a20`, parent `192a7f2f…`).
- Approved original plan blob: `88f6660ffdac976161eedda77fe47a3dd54cad89`; fixed manifest `8c786923…0ce84` (220).
- Amendment `D03-F6-C12-M12-RESOLUTION.md` SHA-256 `042938dec439192e9731db6016ede059f40fcda014aad6d49302fd914b3cf00c`.
- Exact source delta START→TESTED: `crates/quervant-distributed/tests/control/fixture.rs` and `tests/control_etcd.rs` only; no production/config/CI/dependency change.
- Toolchain: 1.98.1, cargo-llvm-cov 0.9.1, `libprotoc 31.1`; etcd 3.6.17 archive `5c6365e0…0909c`, binary `b185e71f…cf8c8`.
- Inventory: 302 library tests; 100 D03 functions (85 original + 15 added); 6 D03 real; 10 D02 real; QA 108.
- Foreign untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` SHA-256 `c286db99…e7c7`; untouched.
- Historical agent-reported H readiness (prior source only): TRUE — 220/220 ledger, 216 markers + 4 exact reuse; all six real parents and 302 library tests pass; static/QA/coverage gates pass.

## Reviewer-verified source identity and pending gates

- Prior FINAL `27fb65fe710b329a611be1c41931be8e33fc9fb5`, tree `d2fa51720ae3ddbcbe4cfb3e3cab802f5e32ab02`, direct parent `aceae7831278cb9be0be5d7048855b276b68d68b`.
- New source checkpoint `f561bdde3289c8f0be2109ba46d8017805c84d4d`, tree `8b82ca309602fcb01e41861bc1d44412d4cadf06`, direct parent prior FINAL. Source delta is exclusively `crates/quervant-distributed/tests/control_etcd.rs`. Original plan blob `88f6660ffdac976161eedda77fe47a3dd54cad89` remains fixed.
- Review identified 40 incorrect non-Delegate command outcome descriptions. The historical ledger is corrected from the literal source assertions, not by altering raw logs. Existing source and log identity remains historical. The corrected TSV needs a fresh checker receipt; the prior ledger hash is not its hash.
- New local verification must retain actual tool/fixture identities, full six dependency-graph receipts, named test inventories, all protected-source checks and all required focused and terminal gates. Those underlying historical local receipts were not independently accessible.
- Reviewer-authored checkpoint delivery is deliberately unqualified; the subsequent coding-agent run must establish actual TESTED and evidence-only FINAL after local gates, not infer PASS from this commit.
