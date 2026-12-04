# PERF-07-H — verified sort-bound pruning

Status: **`PERF07_H_VERIFICATION_INCOMPLETE`**. Code, the eleven library bodies,
the real-Fs I01 and the real-RustFS RF01 terminal lifecycle all pass. Two Q07
sibling subcases and parts of Q02.6/B02.6 remain documented gaps, so the local
acceptance claim is not upgraded to `PERF07_H_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`.

- Production scope: optional metered Single-only physical column bounds owned by
  the verified geometry, and a per-segment block decision inside the existing
  PERF-07-F strict Keyword Top-K route.
- No persisted format, feature bit, public option, dependency, posting/writer/
  compaction change or timing claim.
- Evidence archive: `evidence/perf07h-evidence.tar.gz` (301 regular members,
  `SHA256SUMS` and `members.sha256`, extraction-verified).
- Evidence: `implementation-and-verification.md`, `commands.tsv`,
  `implementation-checklist.tsv`, `decisions.tsv`, `source-identities.md`,
  `correctness-preflight.md`, `plan.md`.
- Runners: `run-local.sh` (source-qualified local gates), `run-rustfs.sh`
  (pinned RustFS terminal/construction sessions).
