# F2 measured values

F2_TESTED: `69d56ecf7dbc3fc50d0195cd8e8a616f5d439aac`.

- D serial/parallel: 16/16.
- B/C: 20/20 and 14/14.
- Physical: 18/18; I01 47/73/15/stale1.
- RustFS: 5/5; RF01 39/27/5/stale1, provider pairs1→1,2→2,1→1; B1 1/1.
- QA03 clippy PASS; QA18 PASS; probe-msrv PASS.
- Full QA01–QA18 and coverage were not rerun for F2; status therefore BLOCKED.
- Q06 cap now proves position_varints30/bytes30 on fresh corrupt-P owners.
- Q03 literal helper fixes and B02 call reduction are executed.
