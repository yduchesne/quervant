# PERF-07-G evidence

## Archive

`terminal-a5a58de.tar.gz` contains the raw receipts for `TESTED_G`
`a5a58deadc03b09e9965b6627bbcc389101b85cd` (tree
`287e5f20d99a75aaf1c732a93361cab7f0f1f64b`) plus the preserved first attempt.

| Member | Content |
|---|---|
| `perf07g-evidence/focused-baseline/{B01,B02,B03}/` | The three prescribed baseline bodies executed at `BASE_G` with the existing PERF-07-F runner |
| `perf07g-evidence/terminal-001-failed-attempt/<GATE>/` | The first complete campaign at `290f007d…`. Every gate passed there except `DOC01`, which failed with exit 2 on whitespace findings in the frozen plan copy. **Preserved as a failed attempt; supports no acceptance claim.** |
| `perf07g-evidence/terminal-002/<GATE>/` | The accepted complete campaign at `TESTED_G` |
| `perf07g-evidence/READY_G.md` | The readiness predicate, one boolean/evidence reference per condition, plus the refreeze record |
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

```sh
sha256sum -c SHA256SUMS
mkdir -p /tmp/perf07g-verify && cd /tmp/perf07g-verify
tar -xzf /path/to/terminal-a5a58de.tar.gz
sha256sum -c /path/to/terminal-a5a58de-members.sha256 --quiet
```

`terminal-a5a58de-members.sha256` lists 413 regular archive members by their
exact archive-relative names. Extraction into a fresh directory verified 413/413
members with no extra unexpected files and no nested archive.

## Source attribution

- Baseline receipts name `BASE_G` `3f0fa2d…` and its tree.
- `terminal-001-*` receipts name `290f007d…` / `a884d8b…`.
- `terminal-002/*` receipts name `TESTED_G` `a5a58de…` / `287e5f2…`.
- The artifact-import commit that ships this archive changes documentation and
  evidence paths only; it is mapped to `TESTED_G` by source equivalence, not by
  re-running the code gates (see the implementation record §7).

No credentials, environment dumps, build targets or unrelated data are included.
