# D03-F1 correctness and traceability

## Review findings closed

| RF | Correction and actual evidence |
|---|---|
| RF01 | `run` now continues only on the exact eight transient errors and returns every other typed error once. `bootstrap_with` uses exactly endpoint 0, no same-operation fallback. F-U01/F-U02 exercise the real `CoordinatorDriver::run`, false compare, compaction, applied-then-lost election, proof loss, fatal `WrongCluster`, sticky rotation and single-endpoint bootstrap. |
| RF02 | `check_committed`, `checked_renewal_until`, bounded `connect_store`, strict active/admin/report/node publication checks, conflict-only bounded re-observation, bootstrap pre-send `Deadline` preservation. F-U03–F-U07 and F-U14 cover equality/after deadlines, TTL4/TTL30, late ack, conflict retention/loss, cancellation and pending futures. |
| RF03 | `StateRecord::next_state_revision` is the sole successor; admin and scheduler paths use it; write-side structural validation enforces caps/counts/initial shape; snapshot enforces `last_writing_term <= term`. F-U08 reaches `VERSION_CAP` and proves `LimitExceeded` with no Txn, accepts `CAP` from `CAP-1`, and covers term and incarnation caps. F-U09 covers future last-term. |
| RF04 | Snapshot rejects advertised roles outside the immutable profile; observations require current catalog binding, exact durable epoch/live incarnation, configured/advertised reader role and core format. Diagnostics count only exact eligible live `Assign` readers. F-U09/F-U10 cover zero IDs, role/profile corruption, future assignment incarnation, Released-while-Assign, stale incarnation and invalidation. |
| RF05 | Control etcd checks actual member/native/revision on Range/Txn; lease replies route through one shared validator; internal key classifier accepts only exact T/S/L/E/V/M shapes and enforces lease/delete ownership. F-U12/F-U13 cover headers, lease DTOs, key shapes and boundaries; real R01/R02/R06 verify actual leased/durable metadata and denial. |
| RF06 | Fourteen F-U families added; existing U01–U35 strengthened and preserved (256 library tests total). F-U11 verifies no-op preservation and accepted-report pruning. |
| RF07 | R01 added exact T0/S0 and absence checks; R02 completes MarkDrain/Released/removal/no-spare; R03 uses an independently built valid changed S plus absent E/V guards; R05 keeps the old process object, proves stale tick/report, recreates the same released name with 16 shards; R06 adds actual attached-lease renewal denial and observer grant evidence. |
| RF08 | RAW client binds native plus member, every response validates both; startup/restart use one absolute deadline; `wait_no_quorum` requires typed quorum-failure on a live survivor; retries accept only transient codes; shutdown tracks the last reaped PID; proxy accepts while relays exist, uses one command deadline and joins owned tasks. |

## New F-U registrations

`d03_f1_u01` … `d03_f1_u14` (14 parent registrations; 54 D03 control tests total).
They use the existing independent model, literal QCTL vectors, scripted ordered
call seam (exact specs, pending/delayed/apply-then-lost actions, `BeforeTxn`
external mutations), and the existing global thread-local tracing collector.
No product `cfg(test)` branch, fake clock hook or synthetic success reply is used
for a committed operation.

## Original families

All original `d03_u01_*` … `d03_u35_*` registrations and assertions are retained
and pass with the corrected contract. The existing 40 D03 tests were not
replaced by different families. Subcase-level outcomes are referenced from the
F-U programs above where they close an originally missing discriminator.

## Commands

- `cargo test -p quervant-distributed --lib`: **256 passed**.
- `cargo clippy -p quervant-distributed --all-targets --all-features -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- `RUSTDOCFLAGS='-D warnings' cargo doc …`: clean.
- QA discovery: **108 passed** (unchanged).
