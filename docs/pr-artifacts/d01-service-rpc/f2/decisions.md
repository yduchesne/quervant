# D01-F2 decision log (plan §10 matrix)

TESTED_F2 `741da1151ced6190dbf49176ea1bf399abdd64ac`.

| ID | Observed trigger | Action taken | Prohibited alternative avoided | Verification |
|---|---|---|---|---|
| M02 | Remote `START` had advanced from the planned `6fcbfea` to `2f5085aad6a2579654604bf7f978b7e4a12646d6` by exactly two Markdown files under `docs/pr-artifacts/d01-service-rpc/f1/`; `BASE` unchanged, ancestry proven, PR open on the same branch, every executable and documentation-contract input byte-identical | Fast-forwarded only and adopted the actual `START`; recorded the full evidence-only diff | Rebasing, force-push, stash or restarting from a stale head | `preflight.md` identity table |
| M03 | Two focused commands with `--exact` selected **zero** tests (libtest needs the fully qualified symbol) | Re-ran with `rpc::server::tests::f1_s10_...` and `rpc::client::tests::f2_c01_...`, confirmed non-zero counts | Treating a zero selection as a pass, or a substring match as evidence | `f2-focused-corrected.txt` (1 and 1 executed) |
| M06 | The first `f2_s02` expectation vector had one extra `(0,0)` entry, so the test failed for the wrong reason | Corrected only the test expectation to the literal prefix sequence; production contract untouched | Weakening the assertion or reshaping the production fix | `f2-expected-red.txt`, then green |
| M04 | Clippy rejected `x >= y + 1` in the new N05 assertion (`int_plus_one`) | Rewrote as `x > y`, semantically identical for the monotonic counter | Adding an `#[allow(clippy::...)]` | Q2-02 clean |
| M13/M06 | The first Q2-03 execution passed but my own `tail` truncated the per-binary counts out of the captured log | Re-ran the identical command once with full capture; both attempts preserved; coverage identical (`95.8478%`) | Presenting an incomplete log as the receipt, or silently re-running until green | `q2-03-attempt1-truncated-log.txt` + `q2-03.txt` |
| M06 | The `f2_s02`/`f2_s07` tests initially relied on a helper before it existed (`f2_assert_internal` dead-code warning) | Added the remaining S03–S07 cases that use it; no production change | Deleting the helper or the assertion | Q2-02 zero warnings |
| M15 | Q2-05 returned `scope=FULL`, `reason=LOCK_UNPROVEN` over the whole PR delta | Accepted `FULL` and recorded the reason (the original #148 lock feature-edge delta) | Editing the classifier, splitting the PR, or forcing `RPC` | `f2-scope.out`, hosted H2 gates |
| M17 | The two pre-existing RustSec advisory versions remain with a byte-identical lock | Preserved the historical maintenance follow-up; no upgrade and no new use of affected APIs | `cargo update` or a waived advisory | Q2-01 frozen-lock proof |
| M18 | Evidence-only Markdown follow-up after `TESTED_F2` | Diff-proven artifact-only commit; cheap Q2-05 re-run on the final head | Another source commit or a status-commit loop | `FINAL_F2` diff proof |

No M01/M05/M07/M08/M09/M10/M11/M12/M14/M16/M19 stop was reached during implementation.
The hosted Maven-429 history belongs to the F1 run and was **not** retried or reused for
F2 acceptance.
