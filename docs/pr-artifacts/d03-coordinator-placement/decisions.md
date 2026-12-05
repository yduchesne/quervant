# D03 decisions and boundaries

## Architecture-affecting decisions

None. The plan's prescribed decisions were implemented as written:

- bounded single durable desired-state record with fenced CAS;
- separate durable term, per-node incarnation, lease-backed leader and live
  records;
- one fresh linearizable catalog anchor with pinned dependent reads, polling
  (no watches/caches);
- three-member etcd qualification with independent coordinator clients and an
  owned client-path partition relay;
- deterministic sticky placement with hard resource/domain constraints and
  limited movement;
- no elective balancing/locality, predictive scaling, automatic resharding,
  mutable capacity or reader eviction;
- conservative 16-node / 16-index / 128-shard / 1–2-reader bounds.

## AUTO-RESOLVE adjustments

| Rule | Observation | Action |
|---|---|---|
| M04 | Pinned `etcd-client 0.20.0` exposes lease keep-alive as an initial consumed response plus an explicit second request; `LeaseClient` has no decode-size builder. | Used one explicit `keeper.keep_alive()` + one verified `stream.message()`; bounded KV client only (lease messages are small). No semantic change. |
| M04 | `tracing` `Interest` lives at `tracing::subscriber::Interest`, and parallel unit tests race thread-local dispatcher callsite interest. | Used the public re-export and switched the trace test to a process-global subscriber gated by a thread-local capture slot; production installs no subscriber. |
| M07/M08 | The first R04 isolation exposed a test-only stale root-oracle channel after a member was intentionally stopped, and a transient leader-transfer read race. | Added bounded `exact_retry`/`snapshot_retry` oracle helpers that reconnect across live owned members; no product behaviour or watchdog was weakened. |
| M08 | A test expected `NodeCapacity::new` to reject bootstrap>reader; that relationship is enforced by `NodeProfile`, as specified. | Corrected the test to assert the profile-level rejection. |
| M08 | The trace test initially expected a committed `reader_reported` event before the node had transitioned from `Bootstrapping`. | Added the required Bootstrapping report step. |
| M08 | A no-op state mutation test asserted the state mod revision was unchanged even when the mutation itself rewrote state. | Corrected the assertion to require a stable global revision (no write by the failed transaction). |

## Coverage note

The merged affected-package coverage group (ordinary + D02 real + D03 real under
one profile set) reports the package at **92.4923%** line coverage, above the
existing >=85% floor. Per-file driver/etcd/types line coverage is below 85%
because several branches are only reachable through real TLS/lease fault states
or impossible-by-construction error paths; no threshold or exclusion was changed
and the package-level policy checker passes.

## Explicit boundaries / residuals (accepted for D03, not release)

- No publication pointer, owner epoch, recovery generation, real writer grant,
  manifest/generation validation, true reader activation/drain, physical shard
  start/stop, destructive cleanup, pin/GC, DR restore, mutable capacity, watch
  API, tenant authorization or public admin RPC.
- D03 cannot prove a process stopped because its lease expired; D04/D05 must
  perform real fencing/activation and D14 owns restore/GC.
- The real suite proves a bounded 3-member loopback topology, client-path
  partition and actual Raft quorum loss/recovery; it is not a production
  multi-region/peer-link partition matrix or an HA/recovery SLO.
- No performance claim and no model-based fuzz claim. Scheduler validation is a
  finite independent oracle plus deterministic cases, not exhaustive Raft
  interleavings.

## Unresolved blockers

None for local acceptance. Hosted qualification and independent review/merge
remain separate human/CI actions. The work package is not marked DONE.
