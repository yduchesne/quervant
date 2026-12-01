# PERF-07-D reviewer local qualification report

- START/LOCAL_TESTED: `5624c039df0181f748652f3f6acf9ecd6064f4ee` (tree `a07f06cda385ee9510843e20725f852c9aea7047`)
- Local and hosted results verified.

## Local focused and terminal results
- D 16/16 serial and parallel; B 20/20; C 14/14; physical 18/18 (I01 47/73/15/stale1).
- RustFS 5/5 (RF01 39/27/5/stale1, provider 1→1,2→2,1→1) and B1 1/1.
- QA01–QA18 PASS; probe-msrv PASS.
- Coverage Lines 94.19% default / 93.83% all features; branches unmeasured.

## Hosted
Reviewer-head Rust CI `46533087011` all five jobs PASS; Comparative Adapters `46533087001` PASS.

## Status
`PERF07_D_REVIEWER_LOCAL_ACCEPTANCE_PASS`.

## Focused evidence completion

Seven focused receipts were newly captured at TESTED `5624c039…` in a clean detached worktree because no reviewer-source pairs existed in the committed archive: `d-serial`, `d-parallel`, `b-regression`, `c-regression`, `physical`, `rustfs-d`, `rustfs-regression`. All JSON receipts prove tested source/tree, exact argv, exit0 and clean source; all raw outputs are losslessly archived as `.raw.b64` with matching bytes/SHA.

Real RustFS used the pinned image `rustfs/rustfs@sha256:1803faef…` on `127.0.0.1:19007`; the accepted run used a lowercase unique bucket. The task-owned container was stopped and removed. One earlier invalid-uppercase-bucket attempt is retained only as uncommitted diagnostics and is not acceptance evidence.

The traceability worksheet now maps all 13 acceptance bodies to exact source paths/lines, literal oracles, adversarial cases and committed focused receipts. The manifest enumerates all 67 artifacts and the encoding inventory round-trips every archived raw file. Existing QA01–QA18 and coverage receipts were reused, not rerun.
