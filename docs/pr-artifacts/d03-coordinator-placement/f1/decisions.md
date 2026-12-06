# D03-F1 decisions

| Rule | Trigger | Action / result |
|---|---|---|
| M04 | `tracing::subscriber::Interest` public re-export; `LeaseClient` keep-alive API shape | Used the public re-export and the pinned initial+explicit keep-alive path; no semantic change. |
| M07 | Test-only QCTL fixture native id differs from the synthetic `0x0102...` literal | Built the expected T0/S0 envelope independently from the actual fixture native id; field layout and checksum recipe unchanged. |
| M07 | R04 no-quorum transport returned `Cancelled` after leader loss | Treated `Cancelled`/`Unknown` as bounded transient transport retries, requiring eventual typed `Unavailable`/`DeadlineExceeded` on a live survivor; no broad acceptance. |
| M08 | F-U conflict tests initially rewrote S with a version-incrementing put, making the next snapshot corrupt | Replaced with an isolated metadata-only mod-revision bump, preserving record version and proving the guard independently. |
| M08 | F-U08 expected `LimitExceeded` from `NodeCapacity` bootstrap/reader mismatch | That relationship is a profile-level rule; the test now asserts it on `NodeProfile`. |
| M08 | F-U01/F-U03 counted bootstrap invocations as unexpected | Switched to exact before/after deltas for invocation counts. |
| M11 | Expected `Conflict` from a real false compare and `LimitExceeded` at caps | Applied exactly; no retry of the submitted spec. |

## Residuals

No pub/readiness/writer-grant/physical activation/DR/GC/performance claim.
Local real topology is three loopback members, not a production partition matrix
or HA SLO. `types.rs` remains below the per-file 85% line mark but the changed
production crate aggregate is 93.5840%, above the existing package floor; no
threshold was changed.
