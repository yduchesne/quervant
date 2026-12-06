# D03-F6 closeout decisions

> **HISTORICAL RECEIPTS — NOT CURRENT QUALIFICATION.** The figures and local receipts below apply only to the previous TESTED_F6_CLOSEOUT `aceae7831278cb9be0be5d7048855b276b68d68b`. The new reviewer-authored source checkpoint is `f561bdde3289c8f0be2109ba46d8017805c84d4d`. Its local and hosted qualification is pending; do not infer readiness H or reuse the prior run as same-head acceptance. The reviewer cannot access the agent's local log bytes or run Rust/etcd in this environment. The original F6 plan and 220-case inventory are unchanged.

| Rule | Trigger | Action | Result |
|---|---|---|---|
| C12 | Fresh `Unknown` for R06-tls-untrusted under the stage-preserving probe | Stopped R06; preserved log; no retry | Reviewer amended the oracle |
| C12-A | Direct `Range(GRpcStatus(Unknown))`, case R06-tls-untrusted, fresh first RPC | Admit only label `rpc-unknown-first-untrusted`; all other Unknown rejected | Amended classifier; final run emitted Cancelled |
| C12-B | Same case returns Cancelled | Keep original `rpc-cancelled-first` | Passed |
| C08-A | Historical cause of the first Unknown not recoverable from the discarded provenance | Record `HISTORICAL_CAUSE_UNDETERMINED`; no retroactive PASS or cryptographic attribution | Preserved failed log |
| C13-A | Pre-format ledger/logs stale | Rebuilt ledger and receipts on TESTED source | 220/220 checker PASS |
| C14B | Prior hosted FULL/PR_MERGE_IDENTITY on old head | Conservative fallback accepted only for that old run; new FINAL must be classified on current base | Documented |
| C18 (historical) | H claimed true on old candidate | Prior TESTED/local gates/evidence-only FINAL reported | Historical only; not current H |

Amendment SHA-256: `042938dec439192e9731db6016ede059f40fcda014aad6d49302fd914b3cf00c`.

Residual limits: the oracle establishes credential-specific rejection at the
connection/first-RPC boundary, not a specific TLS alert or cryptographic stage;
`Unknown` is not generically admissible. Metadata-only control plane; no physical
readiness/publication, DR/GC, exhaustive schedules, SLO or performance claim.

## Independent reviewer closeout decisions (new checkpoint; gates pending)

- C01 transcription repair: all 40 negative CMD primary outcomes are `Conflict` (FalseAtR) or `AmbiguousWrite` (other three), not Delegate success. The source checks these exact errors and independently verifies target image/lease/spec; the subsequent ownership operation is distinct. The corrected historical ledger preserves the original 220 IDs and reported receipts; no retrospective new-candidate PASS.
- C02 source correction: retain direct C12-A exception only for `R06-tls-untrusted` Range/GRpcStatus(Unknown). Inspect up to eight exposed sources (typed wrapped etcd/io errors included), reject any independently exposed disallowed status and reject an uninspected tail, emit sanitized chain labels, and log admitted raw provenance/positive only after full raw equality. Add finite local classifier self-checks within existing R06, no extra registered parent or manifest row. No production/dependency/TLS/timeout/retry change.
- C03 evidence: assertion spans and typed outcome transcription corrected; inaccessible old local bytes and missing command/inventory/synthetic receipts are not invented. New actual focus/terminal receipts must be captured and validated; historical failure preserved and causal uncertainty unchanged.
- Delivery boundary: the maintainer has approved reviewer ownership of the correction and coding-agent ownership of actual local execution. The reviewer checkpoint is unqualified and may be fetched by the agent; this is not an M18/C18 freeze, a new acceptance decision, or authorization to push an incomplete candidate as FINAL. Original decision matrix and C12-A/C12-C remain binding. No F7, merge, release, ready conversion, roadmap DONE or D04 work.

## Reviewer checkpoint compile correction (verification pending)

- CI run `47686829578` on checkpoint `f2fd1b87dfe6e00350cadc8585c842c0d34f54c1`: `workspace` (job 146200422224) and `etcd-catalog` (job 146200422248) both failed compiling `control_etcd` with E0106 at `tls_exposed_source` (lines 2732–2734). The final aggregator (job 146201339124) failed because the selected workspace job failed. This is an introduced test-only compilation regression, not an observed TLS/R06 security failure. The actual failing logs remain available from that immutable run.
- Apply the compiler's exact lifetime correction: `fn tls_exposed_source<'a>(error: &'a (dyn std::error::Error + 'static)) -> Option<&'a (dyn std::error::Error + 'static)>`. No change in error admission, lifetimes of the stored errors, test scope or timeout semantics. No previous acceptance status is promoted. Require new same-source qualification; the failed run cannot be reused.
