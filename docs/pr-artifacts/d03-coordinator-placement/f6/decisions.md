# D03-F6 closeout decisions

| Rule | Trigger | Action | Result |
|---|---|---|---|
| C12 | Fresh `Unknown` for R06-tls-untrusted under the stage-preserving probe | Stopped R06; preserved log; no retry | Reviewer amended the oracle |
| C12-A | Direct `Range(GRpcStatus(Unknown))`, case R06-tls-untrusted, fresh first RPC | Admit only label `rpc-unknown-first-untrusted`; all other Unknown rejected | Amended classifier; final run emitted Cancelled |
| C12-B | Same case returns Cancelled | Keep original `rpc-cancelled-first` | Passed |
| C08-A | Historical cause of the first Unknown not recoverable from the discarded provenance | Record `HISTORICAL_CAUSE_UNDETERMINED`; no retroactive PASS or cryptographic attribution | Preserved failed log |
| C13-A | Pre-format ledger/logs stale | Rebuilt ledger and receipts on TESTED source | 220/220 checker PASS |
| C14B | Prior hosted FULL/PR_MERGE_IDENTITY on old head | Conservative fallback accepted only for that old run; new FINAL must be classified on current base | Documented |
| C18 | H true | Froze TESTED, ran local gates, evidence-only FINAL | FINAL committed |

Amendment SHA-256: `042938dec439192e9731db6016ede059f40fcda014aad6d49302fd914b3cf00c`.

Residual limits: the oracle establishes credential-specific rejection at the
connection/first-RPC boundary, not a specific TLS alert or cryptographic stage;
`Unknown` is not generically admissible. Metadata-only control plane; no physical
readiness/publication, DR/GC, exhaustive schedules, SLO or performance claim.
