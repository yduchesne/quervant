# PERF-07-F artifacts

- `implementation-and-verification.md` — what was built, preserved behaviour, the
  frozen acceptance schedules and the honest per-group status.
- `continuation-checklist.tsv` — the continuation subcase ledger. Every group is
  either `PRESENT_COMPLETE` or `PARTIAL` with the specific remaining item named.
- `commands.tsv` — the gate table with the exact commands.
- `evidence/` — focused receipts for this candidate plus `SHA256SUMS`.
- `run-rustfs.sh` — the pinned RustFS session runner (construction and terminal).

## Status

**`IMPLEMENTATION_IN_PROGRESS`** on the continuation plan. 14 of 16 ledger groups
remain `PARTIAL`; the two real-boundary bodies (I01, RF01) are source complete and
have passing receipts.

The production bounded-execution design is implemented and unchanged. The open
items are additional *test subcases and observations* within the already
authorized design — no new design decision is required. See the ledger's
`remaining` column for each group.

Focused receipts for this candidate: `evidence/T01-focused.log`,
`evidence/T02-focused.log`, `evidence/T03-focused.log`,
`evidence/QA04-focused.log`, `evidence/QA08-focused.log`, with
`evidence/SHA256SUMS`.

Source identity of this artifact set: HEAD `7b1f7d5480f3e10426b8fa39920848651cb60f65`, tree `03bdf801b1d327ac56ae2ef7b9e6b108df9ee07e`.
