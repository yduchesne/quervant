# PERF-07-G evidence

## Archive

`terminal-a5a58de.tar.gz` is preserved historical evidence for `TESTED_G`
`a5a58deadc03b09e9965b6627bbcc389101b85cd` (tree
`287e5f20d99a75aaf1c732a93361cab7f0f1f64b`) plus the preserved first attempt.
It does not verify the later reviewer fixes. Current focused and terminal
verification are pending; see [reviewer fixes](../reviewer-fixes.md).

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
- No retained receipt establishes the two final post-import diff checks. The
  historical `terminal-002/DOC01` checks only `BASE_G..TESTED_G`. Fresh final
  amendment checks and their source identity remain pending.

## Source attribution

- Baseline receipts name `BASE_G` `3f0fa2d…` and its tree.
- `terminal-001-*` receipts name `290f007d…` / `a884d8b…`.
- `terminal-002/*` receipts name `TESTED_G` `a5a58de…` / `287e5f2…`.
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
