# D03-F6 closeout routing and CI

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
