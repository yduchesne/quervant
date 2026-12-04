# PRE-D01-QA F1 — review correction

Reviewed parent: `9a533ac13dcb1a02a4412a8b9cd0b1d4396be65d`. Preserve the prior FULL hosted acceptance as evidence for that revision, not this new candidate.

The additive-lock precheck and the final path reducer must ignore the same admitted DOCS category. Insert `kinds.discard(KIND_DOCS)` before the precheck in `decide`; leave the existing path allowlist, lock proof, document validation, scope reducer and gate aggregation unchanged.

Two new real-Git regression tests use a committed distributed manifest, RPC source, lockfile and roadmap change. They exercise both a main push and the actual two-parent PR merge checkout. Additive lock selects RPC with reason RPC_ADDITIVE_LOCK; modification of an existing package checksum selects FULL with reason LOCK_UNPROVEN. The documentation contains a valid tracked relative link and remains in the reported delta.

Local focused verification (Python 3.13.5, Git 2.47.3, isolated temporary Git repositories): direct clone was unavailable due to DNS; the exact classifier and documentation-validator source blobs were reconstructed from the GitHub connector, with verified Git blob IDs `83577bcb149bbcdf3530b80297b9129768845419` and `a18191bb173bddd598140766cc7b9fb3fb406021`. The new methods were exercised with the existing Repo, lock fixture, and two existing L01/L03 test bodies in an extracted focused unittest module. Original classifier: additive test fails on both push and PR (FULL / LOCK_UNPROVEN); non-additive, L01, L03 pass. Corrected classifier blob `d10b20e7028ef802a1c9a07349b36c83d7d5b259`: all four tests pass. This is focused verification, not a claim that the complete repository suite ran locally. The full QA suite on Python 3.12 and broad FULL qualification remain required in hosted CI on the updated PR.

No Rust source, workflow, dependency, manifest, test selection or prior evidence changed. No local Rust suite rerun. Do not mark the new candidate hosted-qualified until its selected jobs pass.
