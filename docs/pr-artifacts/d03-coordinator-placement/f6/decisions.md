# D03-F6 applied decisions

| Rule | Trigger | Action | Result |
|---|---|---|---|
| M02 | Foreign untracked artifact | Left untouched | Never staged |
| M10 | R06-tls-untrusted returned `Unknown` once in a full roster | Preserved first failure; two isolated runs and full roster retry returned admissible `Cancelled` | R06 passes |
| M12 | Tonic surfaces initial mTLS handshake rejection as `Cancelled` | Reviewer-authorized bounded amendment: admit `Cancelled` only for fresh-client first RPC, one invalid dimension, no caller cancellation, bounded deadline, positive counterpart, state equality, RBAC distinct | 4 TLS negatives pass with provenance |
| M12 | Underlying provenance | Recorded `rpc-cancelled-first` or `connect-stage`, not asserted as a cryptographic stage | Documented |
| M18 | 220/220 ledger PASS, local gates PASS | Froze TESTED_F6 | FINAL_F6 |

## Residual limits

The amended oracle establishes credential-specific connection/RPC rejection at the
transport boundary; it does not claim the precise cryptographic handshake stage was
observed. `Unknown`, arbitrary errors, authenticated permission denials and malformed
responses remain inadmissible. Production error mapping, TLS/RBAC configuration,
deadlines and retry policy are unchanged. Metadata-only control plane; no physical
publication/readiness, DR/GC, exhaustive schedules, SLO or performance claim.
