# PERF-07-F artifacts

- `implementation-and-verification.md` — what was built, preserved behaviour, the
  exact twelve library bodies landed, the explicit deviations/gaps and the source
  audit.
- `decisions.md` — applied preauthorized decision rules and the one recorded
  scoped-design deviation (D25) plus the final blocked disposition (D26).
- `commands.tsv` — per-gate PASS/FAIL/BLOCKED table with the actual commands.

Disposition: **`PERF07_F_IMPLEMENTED_LIBRARY_VERIFIED_INTEGRATION_PENDING`**.

Open gates: `perf07f_i01_real_fs_bounded_execution_lifecycle`,
`perf07f_rf01_real_rustfs_bounded_execution_lifecycle` (and therefore T03, T04–T06,
REMOTE_READY), the literal §5.3 strict byte rows, the §5.5 PF01–PF08 paired-fault
table and candidate-byte refusal, and hosted CI.
