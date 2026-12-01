# Source and coverage provenance

- Original F2 documentation head: `f2eccd589c6c7a8199531c28c98c1dc88634817c`.
- Immutable reviewed/tested executable source: `5624c039df0181f748652f3f6acf9ecd6064f4ee`, tree `a07f06cda385ee9510843e20725f852c9aea7047`.
- Reviewer-local documentation head: `b2fa4ebf5a16dd8a9c49f53e6be29ccc541a9698`.
- First evidence-closeout head: `179fbac494d308e615699f8bc0ea33e08be1031e`.
- The final evidence-only commit SHA is necessarily recorded externally in the PR body/completion report because a commit cannot embed its own SHA.

`git diff --name-only 5624c039..HEAD` contains only `docs/` paths; no executable source, manifest, lock, workflow or benchmark file changed.

Coverage is reused from existing QA11/QA12 receipts:
- Default: 90,303 Lines total / 5,248 missed / 94.19%.
- All features: 91,813 Lines total / 5,663 missed / 93.83%.
- Branches: `0 0 -` = unmeasured, not interpreted as coverage.
- Parser: `evidence/scripts/read_coverage_totals.py`; inputs `evidence/commands/qa11.raw.b64`, `qa12.raw.b64`; output `coverage-summary.raw.b64`.
