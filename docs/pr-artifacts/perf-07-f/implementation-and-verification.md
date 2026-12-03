# PERF-07-F — implementation and verification

## Current source and acceptance state

**Disposition: QA12_QA17_REPAIRED_TARGETED_QA_VERIFIED_PENDING_CI (user-scoped amendment).**

The prescribed implementation and review corrections exist in source. Their
current focused results and terminal qualification must be recorded against the
integrated immutable candidate before acceptance. This report deliberately does
not assign an old TESTED_F or TESTED_F_FIX identity to newly changed tests.

| Identity / state | Current record |
|---|---|
| Project and target PR | `quervant`, `dev/perf-07-f`, PR #141 |
| Merged PERF-07-E base | `91359dbabbb4d815920fb9c1d3d6308fe91eddcf`, tree `ad4e2eb49529eb2936b1ab0d80fdf4ae1352263c` |
| Previous published reports | Archived exactly as of `0a05d7ee4b2c0dd69577e2623a2ace898dafc66c` |
| Integrated repair source | `4a2379c6c97c8a031e372b0734028fe026967236`, tree `5e79789d204443f1e4c97f207dfcd4514b16ba2c`; reviewer implementation source, not a terminal-frozen campaign |
| Focused verification of repaired source | PASS: all12 F bodies, default features, Rust1.85.0, serial; production library check PASS. See `evidence/reviewer-focused-4a2379c.tar.gz`. |
| **TESTED_QA12_QA17_FIX** | **`003d9a5477fa88dfd78d9f2e9bd8a6b0f45d09eb`, tree `63cb180d85ec4287980472558aa7848c6bfc2eeb`** — QA12/QA17 repair candidate (tightened after review), verified from a clean isolated worktree |
| Previous tested source | `5fbae2866bd6cc608b5ee023aed8eeca54c131ea`, tree `86d084cdfa1979b043173de93af7b6551197b55e` — identity of the historical broad campaign receipts |
| Terminal local acceptance | Historical: T01/T02/T03 PASS; QA01–QA11, QA13–QA19 PASS; QA12/QA17 failed once each and passed on retry. Targeted amendment: QA01/QA02, focused stable+MSRV core lints, QA12 (Lines 94.24 %, zero failures) and QA17 (108/0, HF01–HF05 diagnostics) PASS |
| Terminal real-service acceptance | Historical only (not rerun per instruction): RF01 construction PASS; T04/T05/T06 PASS with pairs (1,1),(2,2),(1,1) and exact-ID cleanup |
| Whole-workspace Lines coverage | Historical: 94.56 % default (QA11), 94.24 % all-features (QA12-retry). Targeted amendment: 94.24 % all features (QA12-T) |
| Hosted CI for the repaired source | Not polled (per the verification plan) |
| Roadmap / PR completion | Not DONE; not ready for completion claims |

The applicable authoring standard is
[DETAILED_PR_PLAN_AUTHORING_GUIDE.md](../../DETAILED_PR_PLAN_AUTHORING_GUIDE.md).
The final verification handoff supplies the exact allowed repairs, readiness
conditions, commands and stop rules. The coding agent must not infer a new
implementation design from this status report.

## What F changes

Production source only in the plan's authorized components:

| File | Change |
|---|---|
| `segment/postings.rs` | `PostingsValidationCache::contains_completed_extent` (`pub(super)`, nonblocking exact-key reuse) and `DocFreqPostingsReader::is_certified_for_streaming` (`pub(crate)`, pure frozen-mode predicate). |
| `segment/reader.rs` | `SegmentReader::ready_key_identity` (pure `Ready` peek, no init/hash/UTF-8/poll) and `SegmentReader::prepared_doc_freq_for_streaming` (positions + eligible family + metadata account + exact completed B extent, then the existing checked opener and one frozen certification). |
| `search/execute.rs` | `BOUNDED_BLOCK_ROWS = 128`, `DocIdBlock`, `DocFreqBlock`, `BoundedStrictOutcome`, `CandidateBudget::fork_for_bounded_segment_accounting`, `count_single_term_bounded_with`, `visit_strict_term_bounded_with::<DEFERRED>`, and the `perf07f_observation` `cfg(test)` witness module. |
| `search/unified.rs` | Separate `bounded_count_target` admission, narrow CountOnly integration, narrow strict-ordinal integration with probe → evaluator → authoritative binder → held tail, and the scoped `ForceMaterializedGuard`/`CandidateFaultGuard` controls. |

No format, codec, cursor, schema, storage, provider or dependency change. No
`unsafe`. No new cryptography. No public capability change.

## Preserved behaviour

- CountOnly requires a standalone request, no aggregation, no cursor, no typed
  leaf, root `Lexical(0)`, one compiled `Term` leaf with one analyzed term and
  positive set `{0}`. True `Docs` fields are admissible for count and still never
  enter the numeric Top-K selector. `single_term_postings_eligible` and
  `strict_term_static_target` are unchanged.
- The strict Top-K producer is reachable only inside the already-selected
  C2/C3 route with `Ready` B3 identity and a certified positional proof; eager
  scoring, compact-identity refusal, cold/evicted/refused/contended proofs,
  frequency-only, true `Docs` and legacy-interleaved payloads all keep the
  materialized wrapper.
- Phase order: leaf-entry cancellation poll → one decoder traversal to terminal
  EOF → runtime shape guard → unchanged `N` examination and poll sequence →
  scalar `M` membership polls → certificate agreement → matched/scored admissions
  → release order (matched, leaf, scored) → ledger finish → `M → usize`.
- Only the first candidate error is retained; no later candidate operation runs;
  the authoritative `bind_key_identity` runs exactly once for a non-empty primary
  phase and its error wins; the held partial tail is processed last.

## Review corrections implemented in source

The changes complete the already-prescribed acceptance experiments and preserve
the bounded producer design. Required counters observe real decoder, primary
reservation, candidate, binder and ledger events rather than predicted totals.
Paired private arms reuse held prepared inputs and create fresh mutable execution
state. The twelve frozen F registrations remain the acceptance entry points.

| Group | Corrected acceptance contract |
|---|---|
| Observations / private runners | Shared real candidate hook and counters, actual primary/candidate accounting observations, phase-labelled cancellation, real ledger-drop receipts, held prepared inputs and actual duplicate-mode receipts. |
| R01 / R02 | Literal block contents and strict/count geometry; real valid-framing corruption, cancellation resume, budget-before-decode checks, and recovery on the actual refusing owner. |
| R03 | Five actual encoded marker histories, exact certification histories, Docs zero-frequency/B-cache activity, and pure Building/Unavailable/Ready-contention peeks with unchanged metadata and work witnesses. |
| X01 / X02 | Full operation-omission matrix, literal entry/byte/work/scanned thresholds, overflow and fork invariants, zero stranded reservations and same-owner recovery. |
| X03 / X04 | Paired errors and measured cancellation phases, full long-key refusal/recovery, corruption precedence, route witnesses, and genuine unwind/cleanup. |
| Q01 | Default low-hit duplicate policy, literal projections and five complete result modes, analyzed two-term shape, actual eager/validation activity, and a legacy Single `doc_id` request that reaches the exact postings-proof refusal. |
| Q02 | Independent complete response matrix, actual BM25 K/0 calls, materialized builder receipts, exact physical/live block geometry and structural fallback zero-operation assertions. |
| Q03 | Rank/ExactSet/sticky/collision complete responses and mode/activity witnesses; duplicate-loser arms share prepared inputs, use incoming total 2, observe the binder and actual primary peak 33126, and compare complete healthy recovery. |
| Q04 / Q05 | Real multisegment retained-byte progression and replacement, failure canaries, immutable held PIT views, continuation tokens, and complete sibling request preservation. |
| I01 / RF01 | Fixed real filesystem and pinned RustFS lifecycle bodies, independent literal oracle, provider accounting and cleanup requirements retained. |

This table records source scope. The
[16-group ledger](continuation-checklist.tsv) records focused and terminal
qualification separately; no row becomes an execution PASS from source inspection.

## Remaining verification and evidence

The [command ledger](commands.tsv) retains B0, T01–T06, QA01–QA19 and closeout
commands. T01/T02 must execute the same twelve library bodies with one and eight
threads. I01 requires its full real filesystem schedule and owned-root removal.
RF01 requires the real S3/RustFS path through [run-rustfs.sh](run-rustfs.sh),
construction qualification, and the T04/T05/T06 terminal session with pinned
runtime/image/topology and exact-ID cleanup evidence.

The literal integration success contract remains 48 successful requests, 1260
hit checks, 32 token checks, 4 capability errors and 1 stale-token error, with RF01
provider pairs `(1,1)`, `(2,2)`, `(1,1)`. These are required outcomes to verify;
they are not new observations made by this report. Coverage requires actual
whole-workspace Lines at least 85% in both required feature regimes, with no new
exclusions. Old percentages are historical and do not qualify the repaired tests.

For each executed gate, retain exact argv/cwd, full source/tree, before/after
cleanliness, UTC times, tool versions, selected/pass/fail/ignored counts, raw
output and separate child/logger exits. Preserve failed attempts. Publish real
boundary topology, provider counts and actual cleanup/absence receipts. Keep
terminal inputs immutable; accumulate evidence externally, then package it.
Documentation/evidence follow-ups require an explicit source mapping and a diff
showing no changed verification inputs.

## Historical evidence disposition

The previous five reports and all eleven previous evidence files are retained in
[history/historical-0a05d7e.tar.gz](history/historical-0a05d7e.tar.gz). Archive
members were compared with the original committed bytes and extracted bytes
before the original current-evidence copies were removed. The
[preservation receipt](history/preservation-receipt.txt) and
[checksum manifests](history/README.md) document that operation.

The archived files include short coverage/service summaries and output excerpts
without complete source/time/exit/topology provenance. They also retain stale
source and completion claims. Integrity of those bytes does not establish gate
qualification. Only recovered complete original receipts with proven input
identity/equivalence may be considered for historical reuse. Current changed
assertions require execution on the corrected candidate.

## Residual scope and completion limits

- No timing, throughput, RSS or latency measurement is claimed; PERF-07-I owns
  performance qualification.
- A live duplicate across persisted segments cannot be constructed through the
  supported writer without superseding the old version. The prescribed negative
  test therefore seeds genuine candidates through the real handler over valid
  immutable bytes, then compares both execution arms and healthy public recovery.
- Cache contention and poison use scoped test-only lock operations; they do not
  claim a general concurrent-writer stress campaign.
- Source implementation, focused checks, terminal acceptance, hosted CI and
  independent review are distinct states. Missing evidence is not waived, and
  historical green results do not qualify the repaired source.

## Reviewer focused execution of the completed fixes

All12 F library bodies passed under Rust1.85.0/default/serial on source
`4a2379c6c97c8a031e372b0734028fe026967236`, tree
`5e79789d204443f1e4c97f207dfcd4514b16ba2c`. The production core library check
also passed. These are focused implementation checks; the new full terminal QA,
coverage, real-Fs, RustFS, all-features, parallel and hosted CI gates remain pending.

The complete [reviewer receipt archive](evidence/reviewer-focused-4a2379c.tar.gz)
contains source-qualified logs for the failed first12-body attempt, the corrected
X03 rerun, the final12/12 run and production compilation, plus tool metadata and
logger fixture checks. The first attempt's X03 failure was an incorrect test
expectation: the first geo-sort setup cancellation poll precedes primary-ledger
creation. The repair asserts zero receipts at that exact poll and retains the
actual cleanup assertions at subsequent applicable polls. This was fixed before
the final12/12 run; the failed record is preserved.

## Publication source equivalence

Ordinary Git push lacked checkout credentials. The connected GitHub integration
published equivalent source commit `4cf877b24babf1e77f1cedc065b8044a8ab18bf7`
with exactly the same complete tree `5e79789d204443f1e4c97f207dfcd4514b16ba2c`
as locally tested commit `4a2379c6c97c8a031e372b0734028fe026967236`. Every
changed blob and the complete tree were checked by Git object SHA. The original
raw receipts retain their actual local source identity; no run is falsely
attributed to the API-created commit. The following documentation/evidence commit
changes only the named reports/status/evidence/history paths.

[Publication mapping](evidence/publication-source-equivalence.json) records that
equivalence. [The original local commit bundle](evidence/reviewer-local-commits.bundle)
preserves all local repair/tested-source commits and requires the existing
`0a05d7ee4b2c0dd69577e2623a2ace898dafc66c` base.
