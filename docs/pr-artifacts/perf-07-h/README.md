# PERF-07-H — verified sort-bound pruning

Status: **`PERF07_H_VERIFICATION_INCOMPLETE`**. Code and the eleven library bodies
and the real-Fs I01 pass; the real-RustFS RF01 body is implemented/compiled/listed
but not executed; two Q07 sibling subcases and part of Q02.6/B02.6 are documented
gaps.

- Production scope: optional metered Single-only physical column bounds owned by
  the verified geometry, and a per-segment block decision inside the existing
  PERF-07-F strict Keyword Top-K route.
- No persisted format, feature bit, public option, dependency, posting/writer/
  compaction change or timing claim.
- Evidence: `implementation-and-verification.md`, `commands.tsv`,
  `implementation-checklist.tsv`, `decisions.tsv`, `source-identities.md`,
  `correctness-preflight.md`, `plan.md`.
- Runners: `run-local.sh` (source-qualified local gates), `run-rustfs.sh`
  (pinned RustFS terminal/construction sessions).
