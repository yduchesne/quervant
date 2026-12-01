# Focused evidence provenance

All seven rows were rerun on a clean detached worktree at TESTED `5624c039df0181f748652f3f6acf9ecd6064f4ee` (tree `a07f06cda385ee9510843e20725f852c9aea7047`) with the pinned recorder. No original reviewer-source focused pair existed.

| Label | Disposition | Origin command | Final archive |
|---|---|---|---|
| d-serial | REEXECUTED_FOCUSED | `target/perf07d-focused-evidence-main/commands/d-serial.*` | `evidence/commands/d-serial.json` + `.raw.b64` |
| d-parallel | REEXECUTED_FOCUSED | `target/perf07d-focused-evidence-main/commands/d-parallel.*` | `evidence/commands/d-parallel.json` + `.raw.b64` |
| b-regression | REEXECUTED_FOCUSED | `target/perf07d-focused-evidence-main/commands/b-regression.*` | `evidence/commands/b-regression.json` + `.raw.b64` |
| c-regression | REEXECUTED_FOCUSED | `target/perf07d-focused-evidence-main/commands/c-regression.*` | `evidence/commands/c-regression.json` + `.raw.b64` |
| physical | REEXECUTED_FOCUSED | `target/perf07d-focused-evidence-main/commands/physical.*` | `evidence/commands/physical.json` + `.raw.b64` |
| rustfs-d | REEXECUTED_FOCUSED | `target/perf07d-focused-evidence-r2/commands/rustfs-d.*` | `evidence/commands/rustfs-d.json` + `.raw.b64` |
| rustfs-regression | REEXECUTED_FOCUSED | `target/perf07d-focused-evidence-r2/commands/rustfs-regression.*` | `evidence/commands/rustfs-regression.json` + `.raw.b64` |

The RustFS rows use the task-owned pinned service recorded in `rustfs-topology.md`. An initial attempt with an invalid uppercase bucket name failed before bucket creation and is retained only as uncommitted task diagnostic; the accepted receipts are the lowercase-bucket rerun. Existing QA01–QA18 and coverage receipts were reused without rerun. Hosted CI is cited separately and is not a substitute for these local receipts.
