# D03-F2 real etcd receipts

Focused `cargo test --test control_etcd -- --ignored --test-threads=1` on the
pinned authenticated three-member v3.6.17 fixture:

- `D03_MEMBER_READY` = 20, `D03_MEMBER_REAP` = 20, `D03_REAL_PASS` = 6.
- `D03_REAL_ETCD_GATE_PASS parents=6 members=20`.
- D02 unchanged: `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.

Strengthened evidence includes: R01 exact T0/S0 and absent L/E/V; R02 strict
`drive_until_stable` (no silent exhaustion) and the completed drain sequence;
R03 typed partition failure instead of `.is_err`; R04 typed transient sets for
leader loss and recovery; R05 the literal count-16 route table and same-name
recreation; R06 the wrong logical CID negative plus the existing scoped RBAC,
TLS and attached-lease renewal denial. Fixture `lease_time_to_live` now verifies
the returned lease id; proxy relays drop sockets rather than unbounded shutdown;
parent watchdogs use `timeout_at` and a strict pre-PASS check.

The full F2-P residual real-parent deltas (exact raw delta helper on every
transition, R03 held relay connection, R04 fresh survivor-only product handles,
R05 receipt/delta capture) remain unclaimed; see `decisions.md`.
