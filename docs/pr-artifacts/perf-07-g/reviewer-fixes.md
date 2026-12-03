# PERF-07-G reviewer fixes and historical evidence amendments

Current disposition: **`PERF07_G_LOCAL_ACCEPTANCE_COMPLETE_PENDING_CI`** for the
amendment. The reviewer implemented the specified test and evidence corrections;
the focused and terminal verification delegated to the coding agent is now
complete on `TESTED_G_FIX` `fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree
`5769314ac33609132434b69d5df0c2d7ca2bdce1`) and reported in
[review-fix-verification.md](review-fix-verification.md) with receipts in
[review-fix-commands.tsv](review-fix-commands.tsv). Sections below are the
reviewer's implementation/correction record; the verification-state column was
filled from actual receipts, not from the implementation claim.

## 1. Source identities and scope

| Identity | Value |
|---|---|
| BASE_G | `3f0fa2d6d330e2091c64d7463a9fc2251281e8aa` |
| Reviewed published source/evidence head | `fe08dd0548d2323670360aeb1f03802858a49a29` |
| Historical TESTED_G | `a5a58deadc03b09e9965b6627bbcc389101b85cd` |
| Historical TESTED_G tree | `287e5f20d99a75aaf1c732a93361cab7f0f1f64b` |
| Reviewer-fix committed source | `3160f9954e7445d22336cf8cfc5cd43800ffc573` |
| Reviewer-fix source tree | `f6a153f6d52e1a2ccc3c3641356c3475f6d68fb8` |
| Current test/coverage result | VERIFIED at `fc5a628b…`: Lines 94.62% (default) / 94.31% (all features), zero test failures |

The source corrections are confined to the existing G `cfg(test)` modules in
`search/execute.rs`, `search/unified.rs`, and `segment/postings/perf07g_tests.rs`.
The fixed production seek algorithm, public API, format, cache policy, production
counting and query routing are unchanged by this amendment. The approved
`plan.md` and historical receipt runner are unchanged.

## 2. Implemented review corrections

| Finding | Implemented correction | Verification state |
|---|---|---|
| **R01 — C02 immediate recovery** | Each of the six limit failures is followed immediately by recovery on the same reader and live view with fresh generous meter/budget state. The recovery checks exact counts 257/252, work 1541/1534, scanned 513, live prefix 128/126, full block lists, route/omission observations and ledger release. The old two end-of-group recoveries are removed. The new marker is `arms=18 recovery=6`. | Focused PASS `focused-001/F-C02` (`arms=18 recovery=6`); terminal QA07–QA10 PASS |
| **R02 — S04 refusal seeks** | Each specified unavailable history executes a fresh same-owner `advance(769)`, checks `Some((769, 2))`, 257 decoded rows/polls, zero seek probes/jumps/skips, ordinary positional work, no B activity, sum 513 and no committed-skip flag. Real `Unavailable` state and unchanged metadata are checked before and after. Capacity 0/C−1, both real table fault arms and the conditional C-refusal branch use the helper; the conditional branch requires a real refusal. Existing sticky refusal checks remain. Fault budgets prove no added table charge over the owner-metadata baseline and zero total after owner drop. | Focused PASS `focused-001/F-S04`; terminal QA07–QA10 PASS |
| **R03 — retained contended cursor** | The worker retains one cursor through both phases. Under the held cache lock it advances to `(385, 3)` with 129 rows/polls; after the lock is released it advances the same cursor to `(769, 2)` with 128 rows/polls. The mode remains ordinary DocFreq, with zero seek/B activity. Channel waits remain bounded; release and signal precede joins/assertions. | Focused PASS `focused-001/F-S04`; terminal QA07–QA10 PASS |
| **R04 — remaining S04/S06 assertions** | Three healthy independent 769/770/767 baselines precede cancellation arms. Failed/retry poll counts are exact, retry seeks remain zero, and full pair assertions replace identifier-only checks. Captured-proof eviction also asserts zero B activity. Existing `histories=18` and `arms=9 unwind=1` summaries remain; the new assertions do not add registered test bodies. | Focused PASS `focused-001/F-S04` + `F-S06` (`arms=9 unwind=1`); terminal QA07–QA10 PASS |
| **R05 — Q01/I01 literals** | The shared G2 fixture accepts a reason argument: Q01 supplies `perf07g-q01`, I01 supplies `perf07g-i01`. I01's warm G1 seek asserts the entire `Some((769, 2))` pair. | Focused PASS `focused-001/F-Q01` + `F-I01` (full `PERF07G_I01_PASS` marker); terminal QA07–QA10 PASS |
| **R06 — lint suppression** | The unauthorized function-level `allow(clippy::too_many_arguments)` is removed. `SeekAdmission` groups the two unchanged admission booleans so the helper has seven parameters; literal values and assertions are preserved. | Focused PASS `focused-001/F-S03` (`rows=576`) + four `F-LINT-*` configurations; terminal QA03–QA06 PASS |
| **R07 — evidence and status reconciliation** | Exact archive-relative manifest paths, actual QA17 counts, unsupported focused/final-check claims, explicit historical coverage amendments and current pending status are reconciled without rewriting historical raw evidence. | Independently re-verified: 287 new members, 413 historical members, all hashes; `DOC-BASE`/`DOC-FIX` clean |

The [correction checklist](correction-checklist.tsv) keeps implementation,
focused verification and terminal verification separate. `IMPLEMENTED` never
means the changed body has compiled or passed.

## 3. Preserved historical results

The 24 historical terminal command gates have retained passing receipts at
historical TESTED_G. Both G group runs executed ten bodies; B/F executed 20/12;
the existing F filesystem marker was 48/1260/32/4/1. QA07–QA10 reported
2883/2928/2883/2928 passes with zero failures. Historical Lines coverage was
94.62% default and 94.30% all features. QA17 reported 108 passed, zero failed.
Those results remain attached to their original source.

The earlier campaign at `290f007d818e1138ceeaee35d6e2813008aac229` is also retained.
Its only command failure was DOC01 exit 2 for copied-plan whitespace. Neither
campaign is evidence that the newly added assertions have passed.

### Focused/readiness claims

Only three focused **baseline** receipts are retained: B01/B02/B03 at BASE_G.
The archive contains no preterminal G focused or diagnostic receipts. Claims that
early S02/S03/S06 failures were repaired and rerun, or that the preterminal G/B/F
focused/readiness checks passed, are **UNVERIFIED** as historical execution claims.
This does not establish that those commands never ran; their raw evidence is
absent. No receipt is reconstructed, and terminal logs are not relabeled as
preterminal evidence. The historical checklist now reflects that limitation.

### Historical READY_G coverage-label amendment

`perf07g-evidence/READY_G.md` lines 35–36 remain unchanged inside the archive.
They incorrectly call the first campaign's Regions percentages “Lines.” The raw
TOTAL rows establish:

| Historical receipt | Lines | Regions | Functions |
|---|---:|---:|---:|
| `perf07g-evidence/terminal-001-failed-attempt/QA11/output.log` | 94.62% | 94.85% | 89.27% |
| `perf07g-evidence/terminal-001-failed-attempt/QA12/output.log` | 94.30% | 94.61% | 89.10% |

The accepted historical QA12 campaign has Regions 94.60%, while its Lines
percentage remains 94.30%. The command ledger already distinguished these
coverage fields correctly; this amendment corrects the preserved READY_G prose
without silently modifying it.

### QA17 count correction

Both retained QA17 `output.log` members end with
`script tests: 108 passed, 0 failed`. The old ledger transcription said zero
passed. The two QA17 ledger entries now state 108 passed and zero failed, retain
their own source identities, and retain the first attempt's historical limitation.
No QA17 execution was performed to make this transcription correction.

### Final delta-check correction

The historical implementation record incorrectly said both final post-import
delta checks were recorded in the ledger. Its 51 rows comprise three baseline
commands and two 24-gate campaigns. The historical DOC01 command compares
BASE_G with TESTED_G, before final artifact import. No retained receipt supports
the two historical post-import checks against the published head; that limitation
is preserved. The amendment now supplies fresh receipts: `terminal-001/DOC-BASE`
(`git diff --check BASE_G TESTED_G_FIX`) and `terminal-001/DOC-FIX`
(`git diff --check REVIEWED_G TESTED_G_FIX`), both clean, and the
[verification report](review-fix-verification.md) §8 records the
documentation-only `TESTED_G_FIX..HEAD` delta.

## 4. Archive and manifest preservation

The archive and tool manifest have these unchanged SHA-256 values:

| File | SHA-256 |
|---|---|
| `evidence/terminal-a5a58de.tar.gz` | `014474021ca1a565828bb13987c3a0231cbf8a5344976462a2322a33a9918dcb` |
| `evidence/tool-versions.txt` | `7cc8800eff5f117c309ca18216b70f0f4a7178a6e05ed1bbd8a151f81df1e81f` |

All 413 regular archive members retain their original bytes. The external
`terminal-a5a58de-members.sha256` now names exact tar-relative paths, including
`perf07g-evidence/`. Its old SHA-256 was
`a01d544d64165b44d8646b5f8ee810abefe8490ca09e6206bfb06ef9b34d2ca5`; the corrected
manifest's SHA-256 is
`e5606c9c93629bf12e367aa83772f1687c9eba5cac838c971cfc61c216d00483`.
`SHA256SUMS` is refreshed for that metadata change and includes the separately
published reviewer static-inspection record.

The [evidence instructions](evidence/README.md) use a fresh task-named `mktemp`
directory, so extraction and checksum validation operate from the correct base
without reusing or deleting a shared directory. Independent verification checked
all member hashes and the exact 413-file set, with no links or unsafe paths.
These are artifact-integrity checks, not Rust/test/service acceptance.

The new [source-scope.json](evidence/reviewer-static/source-scope.json) is copied
byte-for-byte from the reviewer's static-inspection output. It records exact
changed-file identities, unchanged production/search prefixes, the scoped diff
check, and unavailable Rust tools. Its `STATIC_INSPECTION_ONLY_NOT_RUST_VERIFICATION`
classification is literal: it is not a compiled/tested-source receipt and cannot
replace any pending formatting, lint, runtime or coverage check.

## 5. Verification boundaries and continuation

No compilation, Rust tests, coverage, RustFS/service campaign or hosted CI polling
was performed while the reviewer applied these fixes; the reviewer environment
lacks Cargo/rustfmt, so the patch itself carried no executable-verification claim.

That verification has since been completed by the coding agent under the
[verification and closeout plan](review-fix-verification-plan.md) on
`TESTED_G_FIX` `fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree
`5769314ac33609132434b69d5df0c2d7ca2bdce1`): formatting, compilation, the 16
focused gates, the 19 terminal gates, both coverage regimes, the real-filesystem G
and F lifecycles and a fresh script-suite run all pass. No local RustFS/S3,
`--ignored`, timing or cross-engine campaign ran, hosted CI is unobserved, and
there is no merge claim. See the
[reviewer-fix verification report](review-fix-verification.md).

The historical full rerun after a whitespace-only plan correction was unnecessary
under §12.2/D21. Future documentation/evidence-only corrections establish complete
source equivalence and perform documentation/link/diff/artifact checks; they do
not restart unchanged code, coverage or service gates. The current Rust test
changes are different inputs and require the checks specified by the handoff.

Successful checkpoints remain record-and-continue points. The correction record
does not authorize changing the design, reducing mandatory assertions, inventing
receipts or waiving a failed gate.
