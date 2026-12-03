# PERF-07-G reviewer-fix decisions

Only decisions actually exercised under this verification contract are listed.
No row was generalized, and no waiver was taken.

| ID | Observed condition | Action | Evidence |
|---|---|---|---|
| D00 | Every phase checkpoint passed (refresh, inventory, focused, readiness, terminal) | Recorded the outcome and continued automatically; no permission was requested | `review-fix-evidence/READY_G_FIX.md`, gate receipts |
| D01 | Local worktree HEAD `fe08dd0` was an ancestor of fetched `origin/dev/perf-07-g` `eed37e2` and the checkout was clean | Fast-forwarded with `git merge --ff-only`; no reset, rebase or force | before/after SHA record in §1 of the verification report |
| D02 | The primary checkout carries an unrelated untracked artifact (`docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt`) | Preserved it untouched and performed all work in the isolated worktree `dev/perf-07-g-wt` | `git status` before/after; artifact still present |
| D05 | The reviewed amendment was authored without a local rustfmt | Ran `cargo +1.98.1 fmt --all`; it changed only `segment/postings/perf07g_tests.rs`; verified the token stream is identical after whitespace removal; committed as `fc5a628` before any source-qualified gate | formatting diff + token-identity check; QA01/QA02 |
| D13 | QA17 reuse was provable (scripts/benchmarks/Cargo inputs byte-identical, only cfg(test) locations changed, same host/tool versions, historical 108/0 + five fixture diagnostics retained) | Executed QA17 **once** on `TESTED_G_FIX` instead of reusing, so the amendment carries a current receipt | `terminal-001/QA17/`: `script tests: 108 passed, 0 failed`, `fixture cases passed: 5` |
| D14 | Closeout changed documentation, ledgers, status paragraphs and evidence only | Proved input equivalence (§8 of the report), refreshed artifact hashes, and ran the docs/diff checks; no Rust/coverage/service rerun | `DOC-BASE`/`DOC-FIX` receipts; final `git diff --name-status` |
| D17 | Disk was 45% during the campaign (below the 60% threshold) | No cleanup performed; no owned output deleted | `terminal-001/DISK/` |
| D19 | Historical preterminal focused/diagnostic receipts do not exist | Kept them **UNVERIFIED** and produced only new real receipts; the historical archive was not reconstructed or rewritten | `evidence/README.md` amendments; `historical-preservation-check.txt` |
| D21 | Hosted CI unobserved after local completion | Finished the pending-CI report and pushed normally; no polling, no merge, no pass claim | this report; PR description |
| D22 | Remaining work was long (aggregate amendment inventory, 16 focused gates, 19 terminal gates, two coverage regimes) | Continued under the unlimited-budget instruction; no scope reduction | correction checklist + gate ledgers |

## Non-triggered rows (verified absent, not assumed)

- **D03**: `FIX_SOURCE` was an ancestor of the fetched branch and the
  `FIX_SOURCE → START_G_FIX` delta was documentation/evidence only, so no
  unexpected executable change was absorbed.
- **D04/D18**: every required toolchain, component, `cargo-llvm-cov`, Bash, Python,
  tar and sha256sum was present; no setup, dependency, feature, CI or production
  change was needed.
- **D06/D07/D08/D10/D11/D12/D15/D16/D20/D23**: the focused amendment compiled and
  ran without a repair (only D05 formatting), no assertion or call was missing or
  mistranscribed, no observation boundary or cancellation adapter had to be moved,
  selectors returned exactly the fixed inventory, no literal/state/error/cleanup
  assertion failed, no nondeterminism occurred, no capture prerequisite failed, the
  contention handshake never timed out (5 s waits retained), no command returned an
  active session identifier, and no unlisted conflict arose.

## Notes

- The S04 poison and S06 read-body panic messages visible in receipts are the
  intentional, caught test-only injections; both bodies assert the caught outcome.
- The conditional exact-C refusal branch did not execute on this host because the
  64-slot table was admitted; the branch remains implemented, and the generous-owner
  positive path plus the capacity/table-fault refusal paths executed.
