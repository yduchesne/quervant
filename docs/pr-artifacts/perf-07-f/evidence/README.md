# PERF-07-F evidence index

## Current terminal campaign (TESTED_F_REVIEW_FIX)

Frozen tested source: **`5fbae2866bd6cc608b5ee023aed8eeca54c131ea`**, tree
**`86d084cdfa1979b043173de93af7b6551197b55e`**.

Raw receipts: `final-campaign-5fbae28.tar.gz` (archive SHA-256
`c0a6db392367969b8c4340f27e70f1cac6373cd93a21a23a36c20c98fa426079`), with a
complete per-member manifest in `final-campaign-members.sha256` (492 members, all
verified after extraction into a fresh external directory). The archive contains,
per gate, the exact argv, cwd, source/tree/cleanliness before and after, UTC
start/end, complete merged output, and the child/tee/source-after/metadata exit
records produced by `run-local.sh`.

Top-level attempt directories inside the archive:

| Directory | Purpose |
|---|---|
| `focused-001/` | readiness: `B0`, `F-INVENTORY`, `F-SET`, `F-I01` |
| `terminal-001/` | first terminal attempt, frozen at `af6b7fa`; stops at QA03 (see D29) |
| `terminal-002/` | complete terminal campaign at `5fbae28` |
| `construction-001/` | RF01 construction session |
| `terminal-rustfs-001/` | T04/T05/T06 terminal RustFS session |

## Two preserved nondeterministic observations

Both are in pre-existing, non-F test infrastructure, both are preserved rather than
discarded, and both passed on every repeat within the same environment.

1. **`terminal-002/QA12` (first all-features coverage run) exited 101.** The
   pre-existing `search::unified::phase4_tests::phase4_u14_cancellation_unwinds_cleanly`
   panicked at `segment/reader.rs:1152` (`injected STORED v2 certificate failure`).
   The cause is the pre-existing `initializer_panic_publishes_nothing_and_poison_fails_closed`
   reader test, which flips the **process-global** `FAIL_STORED_BLOCKS_BUILD` flag for
   a window while other tests may concurrently build a STORED certificate. Its
   `test_serial()` mutex is not taken by the rest of the suite.
   `terminal-002/QA12-retry` passed with Lines 94.55%.
2. **`terminal-002/QA17` (first script-suite run) exited 1.** The fake-`perf`
   fixture reported `fake perf run did not produce perf-report.txt`.
   `terminal-002/QA17-retry-1` and `QA17-retry-2` both passed 108/0, and the same
   script passes 108/0 on the untouched `af6b7fa` baseline.

Neither observation is attributable to the F delta: the F source is identical in both
runs, the failing bodies are unchanged predecessor tests, and the baseline reproduces
neither. They remain reported as nondeterministic rather than waived.

## Historical material

- `reviewer-focused-4a2379c.tar.gz` + `reviewer-focused-members.sha256` +
  `reviewer-local-commits.bundle` + `publication-source-equivalence.json` — the
  reviewer's focused receipts and source-equivalence mapping. Verified intact.
- `../history/historical-0a05d7e.tar.gz` + `members.sha256` — the earlier published
  evidence, preserved byte-for-byte. Not used to close current gates.
