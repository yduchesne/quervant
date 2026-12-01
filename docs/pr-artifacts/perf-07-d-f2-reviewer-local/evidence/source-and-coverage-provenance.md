# Source and coverage provenance

- Reviewer implementation / immutable locally tested executable source:
  `5624c039df0181f748652f3f6acf9ecd6064f4ee`
  tree `a07f06cda385ee9510843e20725f852c9aea7047`.
- Earlier documentation-only head: `f2eccd589c6c7a8199531c28c98c1dc88634817c`.
- Final evidence-closeout head: created below and recorded in the terminal
  receipt / PR body.

`git diff --name-only 5624c039..HEAD -- crates Cargo.toml Cargo.lock
.github/workflows benchmarks` is empty: no executable source changed after the
tested revision.

Coverage parser inputs:
- `qa11.raw.b64` (default): Lines 90,303 total / 5,248 missed / 94.19%.
- `qa12.raw.b64` (all features): Lines 91,813 total / 5,663 missed / 93.83%.
- Branch coverage was reported by the tool as `0 0 -` (unmeasured); it is not
  interpreted as a percentage PASS.
