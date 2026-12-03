# Current PERF-07-F verification receipts

Status: **SOURCE_IMPLEMENTED_VERIFICATION_PENDING**.

No terminal qualification receipt for the repaired source is published here yet.
The earlier files are preserved without alteration in
[the historical archive](../history/README.md); their removal from this directory
does not waive a gate or rewrite an earlier result.

For each new executed gate, publish the exact argv, cwd, full input commit/tree,
before/after source-cleanliness checks, UTC start/end, exact tool versions, feature
regime, selected/pass/fail/ignored counts, complete output, separate child/logger
exit statuses, and checksums. Preserve failed attempts separately. Real-boundary
receipts also require topology, provider pairs, owned names/paths, and actual
cleanup/absence evidence.

A focused receipt may be reused only when its complete inputs are proven
equivalent to the frozen candidate. Record that mapping explicitly. A summary,
coverage percentage, test-name count, or source annotation alone is not a raw
qualification receipt. Populate [the command ledger](../commands.tsv) and
[the subcase ledger](../continuation-checklist.tsv) only from observed evidence.

## Reviewer focused archive

- [reviewer-focused-4a2379c.tar.gz](reviewer-focused-4a2379c.tar.gz): complete
  original qualified logs, source checks and statuses.
- [SHA256SUMS](SHA256SUMS): archive and member-manifest integrity.
- [reviewer-focused-members.sha256](reviewer-focused-members.sha256): every raw member.

Members `FOCUS12_FINAL/` and `PCHECK/` pass on source4a2379c; `X03_FIX/` passes
on e2cd0ed; `FOCUS12/` preserves the earlier11/12 failed attempt on f9f6719.
`reviewer-manifest.json` records actual tools and attempt mapping.
`logger-self-check/` is a separate isolated empty-git logger test, not an engine
acceptance gate. No terminal acceptance, remote or coverage result is inferred.

The [publication mapping](publication-source-equivalence.json) proves full-tree
equality between the actual locally tested4a2379c and API-published4cf877b.
The [local Git bundle](reviewer-local-commits.bundle) preserves the original
commit identities for independent inspection; it requires base0a05d7e. Its SHA-256
is included in SHA256SUMS. Publication changes commit metadata, not tested bytes.
