# PERF-07-G evidence

## Archive

`terminal-a5a58de.tar.gz` is preserved historical evidence for `TESTED_G`
`a5a58deadc03b09e9965b6627bbcc389101b85cd` (tree
`287e5f20d99a75aaf1c732a93361cab7f0f1f64b`) plus the preserved first attempt.
It does not verify the later reviewer fixes.

`review-fix-fc5a628bc6ef.tar.gz` is the current amendment evidence for
`TESTED_G_FIX` `fc5a628bc6ef970e83ae319e634e26bf4a05e84b` (tree
`5769314ac33609132434b69d5df0c2d7ca2bdce1`). It contains the readiness record,
tool/environment manifest, production-protection and historical-preservation
checks, and the raw `focused-001` (16 gates) and `terminal-001` (19 gates) receipts.
See the [reviewer-fix verification report](../review-fix-verification.md).

| Member | Content |
|---|---|
| `perf07g-evidence/focused-baseline/{B01,B02,B03}/` | The three prescribed baseline bodies executed at `BASE_G` with the existing PERF-07-F runner |
| `perf07g-evidence/terminal-001-failed-attempt/<GATE>/` | The first complete campaign at `290f007d…`. Every gate passed there except `DOC01`, which failed with exit 2 on whitespace findings in the frozen plan copy. **Preserved as a failed attempt; supports no acceptance claim.** |
| `perf07g-evidence/terminal-002/<GATE>/` | The historical passing command campaign at `TESTED_G`; passing bodies do not close the subsequently identified missing assertions |
| `perf07g-evidence/READY_G.md` | Preserved historical readiness/refreeze record; unsupported focused claims and mislabeled coverage fields are amended below |
| `perf07g-evidence/tool-versions.txt` | Pre-campaign tool/environment capture |
| `perf07g-evidence/terminal-002-summary.tsv` | Per-gate exit status and UTC start/end of the accepted campaign |
| `perf07g-evidence/terminal-002-driver.log` | Driver transcript for the accepted campaign |
| `perf07g-evidence/run-terminal.sh` | The task-owned sequential driver (outside the repository during the campaign) |

Each `terminal-002/<GATE>/` directory contains, from the source-qualified runner:

| File | Meaning |
|---|---|
| `argv.txt` | The exact command argv |
| `cwd.txt` | Working directory |
| `start.utc`, `end.utc` | UTC boundaries |
| `source-before.txt`, `source-after.txt` | `expected_head`, actual `head`, `tree`, `cwd`, clean status and experiment-override checks |
| `output.log` | Combined stdout/stderr |
| `status.txt` | `source_before_exit`, `command_exit`, `tee_exit`, `source_after_exit`, `metadata_exit` |

A command `exit 0` alone is not acceptance: `tee_exit`, `source_after_exit` and
`metadata_exit` must also be 0, and the combined output was inspected for the
literal results recorded in the checklist and command ledger.

## Extraction and verification

Run from the repository root. The task-owned extraction directory is new on every
invocation; the commands do not remove or reuse another task's directory.

```sh
PERF07G_EVIDENCE_DIR="$(pwd)/docs/pr-artifacts/perf-07-g/evidence"
(cd "$PERF07G_EVIDENCE_DIR" && sha256sum -c SHA256SUMS) || exit 1
PERF07G_VERIFY_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/perf07g-archive-verify.XXXXXX")" || exit 1
tar -xzf "$PERF07G_EVIDENCE_DIR/terminal-a5a58de.tar.gz" -C "$PERF07G_VERIFY_ROOT" || exit 1
(cd "$PERF07G_VERIFY_ROOT" && sha256sum -c "$PERF07G_EVIDENCE_DIR/terminal-a5a58de-members.sha256" --quiet) || exit 1
printf 'Verified extraction retained at %s\n' "$PERF07G_VERIFY_ROOT"
```

`terminal-a5a58de-members.sha256` lists 413 regular archive members by their
exact archive-relative names, including the `perf07g-evidence/` prefix. The
reviewer regenerated this manifest from the unchanged archive and verified all
413 member hashes, the exact file set and the absence of unsafe paths or links.
The former manifest omitted that prefix, so the former extraction instructions
looked for files in the wrong directory. Only the external manifest and its
checksum changed; archive bytes, raw receipts and the tool manifest are unchanged.

`review-fix-fc5a628bc6ef-members.sha256` lists 287 regular members by their exact
tar-relative names, including the `review-fix-evidence/` prefix. It was generated
from the archive's own regular-file set and independently verified by extracting
with `tar -C <fresh dir>` and running `sha256sum -c` **inside** that same directory.
The new archive is reproduced with:

```sh
REV_DIR="$(pwd)/docs/pr-artifacts/perf-07-g/evidence"
PERF07G_NEW_VERIFY_ROOT="$(mktemp -d /tmp/perf07g-review-fix-verify.XXXXXX)" || exit 1
tar -xzf "$REV_DIR/review-fix-fc5a628bc6ef.tar.gz" -C "$PERF07G_NEW_VERIFY_ROOT" || exit 1
(cd "$PERF07G_NEW_VERIFY_ROOT" && sha256sum -c "$REV_DIR/review-fix-fc5a628bc6ef-members.sha256" --quiet) || exit 1
```

`review-fix-final-delta.txt` is the source-qualified final delta receipt: it
records `git diff --name-status` and both `git diff --check` runs against the
documentation/evidence commit that ships this evidence, plus the clean status of
that head. It is retained outside the campaign archive because it necessarily
post-dates the campaign.

`tool-versions-review-fix-fc5a628bc6ef.txt` is the pre-campaign capture for the
amendment (Rust 1.98.1 and 1.85.0, components, `cargo-llvm-cov` 0.9.1, host tools,
relevant environment settings and disk).

## Explicit amendments to the preserved records

- The archive contains the three `focused-baseline` receipts and two terminal
  campaigns. It contains no retained preterminal G focused/diagnostic receipts.
  Claims of such focused PASS results in `READY_G.md` are **UNVERIFIED**. Terminal
  results remain historical evidence at `a5a58de…`; they are not retrospectively
  classified as preterminal readiness evidence.
- `READY_G.md` lines 35–36 label first-attempt Regions percentages as Lines.
  The actual first-attempt QA11 values are **Lines 94.62%, Regions 94.85%,
  Functions 89.27%**; QA12 values are **Lines 94.30%, Regions 94.61%, Functions
  89.10%**, from the respective `terminal-001-failed-attempt/QA11/output.log`
  and `QA12/output.log` TOTAL rows. The historical archive is not rewritten.
- Both QA17 logs end with `script tests: 108 passed, 0 failed`. The command ledger
  now transcribes those actual script counts for both attempts.
- No retained receipt establishes the historical post-import diff checks; the
  historical `terminal-002/DOC01` checks only `BASE_G..TESTED_G`. The amendment
  supplies fresh `DOC-BASE` (`BASE_G..TESTED_G_FIX`) and `DOC-FIX`
  (`REVIEWED_G..TESTED_G_FIX`) receipts in `terminal-001`, and the report records
  the final documentation-only `TESTED_G_FIX..HEAD` delta.
- The historical archive remains byte-identical: `terminal-a5a58de.tar.gz`
  `0144740…`, `tool-versions.txt` `7cc8800…`, all 413 members unchanged; only this
  manifest and the outer `SHA256SUMS` were corrected (R07).

## Source attribution

- Baseline receipts name `BASE_G` `3f0fa2d…` and its tree.
- `terminal-001-*` receipts name `290f007d…` / `a884d8b…` (historical first attempt).
- `terminal-002/*` receipts name `TESTED_G` `a5a58de…` / `287e5f2…` (historical).
- The amendment archive's `review-fix-evidence/focused-001/*` and
  `review-fix-evidence/terminal-001/*` receipts name `TESTED_G_FIX` `fc5a628b…` /
  `5769314a…`.
- The historical artifact import through reviewed head
  `fe08dd0548d2323670360aeb1f03802858a49a29` changes documentation/evidence only
  relative to `TESTED_G`; its mode-only runner/plan changes do not change their
  contents. Later reviewer fixes change tests and require their own verification.
- Documentation-only corrections require source-equivalence and documentation
  checks. They do not restart unchanged code/coverage/service QA.

## Reviewer static inspection

[reviewer-static/source-scope.json](reviewer-static/source-scope.json) is a new,
separate **STATIC INSPECTION ONLY** record, not a member of the historical archive.
It records the three changed test-file identities, the byte-identical production
`postings.rs`, unchanged search-file prefixes before the G test modules, a scoped
diff check and the absence of Cargo/rustc/rustfmt in the reviewer environment.
It does not establish formatting, compilation, test, coverage or runtime PASS.
Its checksum is included in `SHA256SUMS`; it has no effect on the historical
413-member archive or its raw receipts.

[reviewer-static/artifact-checks.json](reviewer-static/artifact-checks.json) records
the separate artifact/hash/link checks performed while applying the corrections.
It is also static evidence, captured before the verification-plan publication;
it is not a Rust gate or a final coding-agent verification result.

No credentials, environment dumps, build targets or unrelated data are included.
