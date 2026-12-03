# PERF-07-F evidence index

## Current targeted amendment (tightened)

Frozen source: **`003d9a5477fa88dfd78d9f2e9bd8a6b0f45d09eb`**, tree
**`63cb180d85ec4287980472558aa7848c6bfc2eeb`**. This candidate tightens the QA12
regression's id/field assertions and the QA17 fixture's argument, payload and case
checks.

Raw receipts: `targeted-qa12-qa17-003d9a5.tar.gz` (SHA-256
`05e79aa75ef1bba0e826d7f46da990c28cfd64cf6fea642bd26cf0758f8e0c31`), with a
complete member manifest in `targeted-qa12-qa17-003d9a5-members.sha256`
(113 members, all verified after extraction into a fresh external directory).
It includes `perf07f-targeted-tmp/tool-versions.txt`, an **original capture** of the
actual `rustc`/`cargo`/`llvm-cov`/`git`/`bash`/`python3` version commands and the
`perf`/`heaptrack` locations, taken on this candidate (UTC timestamp, source head and
tree, and cwd recorded in its header).

Members: `perf07f-targeted-tmp/{F12-D,F12-A,F12-M,F12-U,F17-S-HELPER,F17-S-SUITE,F17-H,F17-B,QA01,QA02,LINT-STABLE-CORE,LINT-MSRV-CORE,QA12,QA17}/`,
each holding argv, cwd, source/tree/cleanliness before and after, UTC start/end,
complete merged output and the child/tee/source-after/metadata exits.

Results on this candidate: QA12 Lines **94.24 %** (Regions 94.56 %, Functions
89.04 %), zero test failures; QA17 108/0 with the five fixture diagnostics HF01
CAPTURED, HF02 BUILD_REFUSED, HF03 RECORD_REFUSED, HF04 REPORT_REFUSED, HF05
EMPTY_REPORT.

## Superseded targeted attempt

`targeted-qa12-qa17-34fd3a6.tar.gz` (SHA-256
`c9c5ed9b4a67879d44cf81f622100e3160cd3836b87bc733b291603cf710b757`, 112 members) is
the earlier targeted attempt at `34fd3a6`. It is preserved unchanged: its QA12/QA17
runs passed, but its new regression discarded the returned doc ids in the healthy
reads and its fixture compared arguments as joined strings and payloads through
`$(cat ...)`. Its results are not the current acceptance record.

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
