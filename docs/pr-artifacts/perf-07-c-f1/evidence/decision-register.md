# PERF-07-C-F1 decision register

| ID | Observation | Category | Action | Evidence | Disposition |
| --- | --- | --- | --- | --- | --- |
| D01 | `origin/main` = BASE_C `fdb04e4`; PR #137 head = FIX_BASE `564c2d1`; branch tree `cfbd5e0` | AUTO-RESOLVE | Use FIX_BASE and update PR #137 in place | Preflight git/PR output | OK |
| D03 | One foreign untracked `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` in the checkout | AUTO-RESOLVE | Preserve untouched; never stage it | `git status` before/after | OK |
| D04 | Q04 primary `when` is `FieldOptions::new(true,true,true)` | AUTO-RESOLVE | Preserve and ratify as an original-plan correction | `q04_schema`, Q04 pass | OK |
| D05 | Source supports g2→local g3→absent-key tombstone→remote g4→cold one-segment | AUTO-RESOLVE | Implement exactly §7's fixed key `perf07c-rf01-absent-publish` and sequence | RF01 receipts | Pending execution |
| D09 | Original `control-empty/build2.json` and `control-ready/build2.json` exist and match the recorded runner argv/executable | AUTO-RESOLVE | Archive recovered bytes and linkage; reuse original control results | recovery JSON + original receipts | Pending archive |
| D11 | Original RED object `7f1da7a` present, tree `64e008e`, parent BASE_C | AUTO-RESOLVE | Archive raw commit/patch/source and verify witness equality | original-red evidence | Pending archive |
| D14 | Final coverage table header matches, line >=85, branch columns `0/0/-` | AUTO-RESOLVE | Record regions/functions/lines correctly; branches unmeasured | coverage parser output | Pending execution |

Deviations and any newly triggered rows are appended during execution.
