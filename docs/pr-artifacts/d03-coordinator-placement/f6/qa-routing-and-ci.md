# D03-F6 closeout routing and CI

> **HISTORICAL RECEIPTS — NOT CURRENT QUALIFICATION.** The figures and local receipts below apply only to the previous TESTED_F6_CLOSEOUT `aceae7831278cb9be0be5d7048855b276b68d68b`. The new reviewer-authored source checkpoint is `f561bdde3289c8f0be2109ba46d8017805c84d4d`. Its local and hosted qualification is pending; do not infer readiness H or reuse the prior run as same-head acceptance. The reviewer cannot access the agent's local log bytes or run Rust/etcd in this environment. The original F6 plan and 220-case inventory are unchanged.

Current main `f2c5a244…` and the exact current-guide merge tree are used.
TESTED synthetic fixture `9654f6a5b3c3cfd54e36093d6f6e48d46f7ab306`
(tree `1cc97d03…`, parents `[f2c5a244…, aceae783…]`) classifies
`scope=FULL`, `reason=OTHER_PATHS`.

The prior hosted run for `1b083ab` used historical base metadata and reported
`FULL / PR_MERGE_IDENTITY`; that is the documented conservative fallback, not this
candidate's proof. FINAL synthetic classification is run before push; the current
hosted run must be for the exact FINAL head with ordered parents `[main, FINAL]`,
all seven selected jobs and `QA_GATE_PASS scope=FULL`. Actual results go in the PR
comment.

## Historical hosted result independently verified; new run pending

- Run `47684607573`, head `27fb65fe710b329a611be1c41931be8e33fc9fb5`, checkout `d0cfb8f9da8624c17458d3ecf207e0a670be671d`, tree `782ebfbafd4f5ae6bc14d087eaa600430ae249ac`, ordered parents `[f2c5a2440bb37a7f68785379e8641302861a0ee5, 27fb65fe710b329a611be1c41931be8e33fc9fb5]`. Head-to-merge delta exactly the authoring guide (blob `6b0224e004fb5cede4fce6e6ba6f48a2c466313a`).
- Actual scope JSON: `{"base":null,"head":"d0cfb8f9da8624c17458d3ecf207e0a670be671d","paths":[],"reason":"PR_MERGE_IDENTITY","scope":"FULL"}`. Workflow metadata exposed historical base `8d8e395581fbaaf11b07a1f5c00bd6339a163665`; conservative FULL accepted under C14B. Scope, etcd-catalog, RustFS, adapter and Python jobs observed successful; workspace was running, rust aggregator pending at review. No claim later completion.
- Prior local synthetic FINAL receipt is not present in the committed documents. Do not invent it. Obtain both actual current TESTED and FINAL synthetic receipts and post the actual final hosted qualification comment. All seven selected current-head jobs and aggregator remain required; no rerun solely for conservative FULL routing.
