# PERF-07-F artifacts

- `implementation-and-verification.md` — what was built, preserved behaviour, the
  frozen acceptance schedules and the honest per-group status.
- `continuation-checklist.tsv` — the continuation subcase ledger. Every group is
  either `PRESENT_COMPLETE` or `PARTIAL` with the specific remaining item named.
- `commands.tsv` — the gate table with the exact commands.
- `evidence/` — focused receipts for this candidate plus `SHA256SUMS`.
- `run-rustfs.sh` — the pinned RustFS session runner (construction and terminal).

## Status

**Code complete.** All 16 continuation ledger groups are `PRESENT_COMPLETE` with
their required subcases and observations implemented. The two real-boundary bodies
(I01, RF01) are source complete with passing receipts.

Closed in the latest passes: owner-based test primitives so every recovery runs on
the refusing owner; PF05/PF06 paired cancellation at the measured decoder-129 and
both Ready-binder ordinals with phase traces; X03's real corruption-precedence
controls (P256, D0, C0, P256+D0, C0+P256+D0); Q05's BATCH and AGG siblings.

The production bounded-execution design is implemented and unchanged. The open
items are additional *test subcases and observations* within the already
authorized design — no new design decision is required. See the ledger's
`remaining` column for each group.

Focused receipts for this candidate: `evidence/T01-focused.log`,
`evidence/T02-focused.log`, `evidence/T03-focused.log`,
`evidence/QA04-focused.log`, `evidence/QA08-focused.log`, with
`evidence/SHA256SUMS`.

Source identity of this artifact set: HEAD `fd25b98fc125ffc318e9565f40514a8a85ded4b5` (the commit preceding this documentation-only commit).
