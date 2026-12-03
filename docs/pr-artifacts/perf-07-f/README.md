# PERF-07-F artifacts

## Current disposition

**QA12_QA17_REPAIRED_TARGETED_QA_VERIFIED_PENDING_CI** (user-scoped amendment).

The StoredBlocks fault hook is now thread-local with an RAII, thread-bound guard, and the fake-profiler fixture is an isolated five-case harness with strict contract validation. Targeted QA passes on `003d9a5`: QA01/QA02, focused core lints (stable + MSRV), QA12 with Lines 94.24% and zero test failures, and QA17 with 108/0 and the HF01-HF05 diagnostics. Per instruction, no T01-T06, RF01, service, separate workspace-test or default-coverage campaign was rerun; those remain historical evidence at `5fbae28`.

TESTED_F_REVIEW_FIX is `5fbae2866bd6cc608b5ee023aed8eeca54c131ea` (tree
`86d084cdfa1979b043173de93af7b6551197b55e`). T01/T02/T03, the RF01 construction
session, T04/T05/T06, QA01-QA11 and QA13-QA19 pass on that tree, with
whole-workspace Lines coverage 94.56% default and 94.55% all features. QA12 and
QA17 each failed once in pre-existing non-F test infrastructure and pass on repeat
and on the `af6b7fa` baseline; both failures are preserved and reported, not waived
(`decisions.md` D29-D31). Hosted CI was not polled.

## Current files

- [Implementation and verification](implementation-and-verification.md) describes
  the fixed behavior, corrections, verification state, and remaining receipts.
- [Continuation checklist](continuation-checklist.tsv) has exactly 16 groups and
  separate source, focused, and terminal states.
- [Command ledger](commands.tsv) retains the exact mandatory gate commands;
  current outcomes remain unrecorded until they are observed.
- [Current evidence](evidence/README.md) links the published focused results and defines the
  provenance required for the remaining terminal receipts.
- [Decision register](decisions.md) separates historical events from the current
  D27 reconciliation and D28 focused repair result.
- [RustFS harness](run-rustfs.sh) owns the pinned construction and terminal
  service sessions.

## Preserved history

The previous reports and all previous evidence files are preserved byte-for-byte
in [the historical archive](history/README.md), together with member checksums
and a verified extraction receipt. Those files include summaries and output
excerpts with incomplete provenance. Their checksums establish integrity, not
qualification of the repaired source. Historical PASS assertions are not reused
as current acceptance merely because their bytes were retained.

## Verification boundary

Finish focused checks and the full source/assertion inventory before freezing
terminal inputs. Execute the mandatory local and real-service gates only after
their readiness prerequisites hold. Ordinary successful checkpoints require no
renewed permission. A concrete isolated external blocker affects its dependent
gates; independent authorized verification and evidence work continue.

No timing, throughput, RSS, or latency claim is made by F. PERF-07-I owns
performance qualification. The current status does not authorize merge or mark
the roadmap stage DONE.

## Reviewer focused result

The completed repair source is `4a2379c6c97c8a031e372b0734028fe026967236`
(tree `5e79789d204443f1e4c97f207dfcd4514b16ba2c`). All12 F library bodies
passed on Rust1.85.0/default/serial, and the production core-library check passed.
The new terminal QA, coverage, real-Fs/RustFS, all-features, parallel and CI campaign
has not been claimed. See the [focused receipts](evidence/README.md) and the
[local gate logger](run-local.sh). Successful checkpoints do not require a stop;
the separate verification handoff specifies the narrow repair authority and gates.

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
