# PERF-07-F evidence index

## Current targeted amendment

Frozen source: **`34fd3a664ae1fff704c92afd95226fab45bed6b4`**, tree
**`c91c8905ea14a66fde7438925224e310d504b384`**.

Raw receipts: `targeted-qa12-qa17-34fd3a6.tar.gz` (SHA-256
`c9c5ed9b4a67879d44cf81f622100e3160cd3836b87bc733b291603cf710b757`), with a
complete member manifest in `targeted-qa12-qa17-34fd3a6-members.sha256`
(112 members, all verified after extraction into a fresh external directory).

Members: `perf07f-targeted-tmp/{F12-D,F12-A,F12-M,F12-U,F17-S-HELPER,F17-S-SUITE,F17-H,F17-B,QA01,QA02,LINT-STABLE-CORE,LINT-MSRV-CORE,QA12,QA17}/`,
each holding argv, cwd, source/tree/cleanliness before and after, UTC start/end,
complete merged output and the child/tee/source-after/metadata exits.

Tool provenance for this amendment: stable `rustc 1.98.1 (48a229cea 2026-09-01)`,
`cargo 1.98.1`, MSRV `rustc 1.85.0 (4d91de4e4 2025-02-17)`, `cargo 1.85.0`,
`cargo-llvm-cov 0.9.1`, `git 2.43.0`, Bash 5.2.21, Python 3.12.3; `perf` and
`heaptrack` are both installed, so `test-scripts.sh` skips its two UNAVAILABLE
branches and reports 108 passed / 0 failed.

Results: QA12 Lines **94.25 %** (Regions 94.56 %, Functions 89.04 %), zero test
failures; QA17 108/0 with the five fixture diagnostics HF01 CAPTURED,
HF02 BUILD_REFUSED, HF03 RECORD_REFUSED, HF04 REPORT_REFUSED, HF05 EMPTY_REPORT.

## Previous campaign (historical)

`final-campaign-5fbae28.tar.gz` (SHA-256
`c0a6db392367969b8c4340f27e70f1cac6373cd93a21a23a36c20c98fa426079`) holds the
terminal campaign for `5fbae2866bd6cc608b5ee023aed8eeca54c131ea` under
`perf07f-campaign-tmp/{focused-001,terminal-001,terminal-002,construction-001,terminal-rustfs-001}/`.
That archive has **no complete tool-version manifest**; that limitation is recorded
rather than repaired retroactively.

Two attempts in that campaign are preserved as failures rather than rewritten:

- `terminal-001/QA03`–`QA06` failed with `clippy::type_complexity` on all four
  configurations (including MSRV) before the `PeekActivity` alias.
- `terminal-002/QA12` and `terminal-002/QA17` failed once each. Their successful
  retries are `QA12-retry` (Lines **94.24 %**, Regions 94.55 %, Functions 89.04 %)
  and `QA17-retry-1`/`QA17-retry-2`. Neither historical cause was diagnosed from
  those receipts; the QA12 cause was identified later and fixed by the targeted
  amendment above.

Claimed "baseline/candidate QA12 repeats" and a claimed baseline QA17 receipt were
never retained as files; they are marked unverified and are not used as acceptance
support.

## Historical material

- `reviewer-focused-4a2379c.tar.gz` + `reviewer-focused-members.sha256` +
  `reviewer-local-commits.bundle` + `publication-source-equivalence.json` — the
  reviewer's focused receipts and source-equivalence mapping. Verified intact.
- `../history/historical-0a05d7e.tar.gz` + `members.sha256` — the earlier published
  evidence, preserved byte-for-byte. Not used to close current gates.
