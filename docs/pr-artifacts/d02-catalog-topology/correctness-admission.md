# D02 correctness admission (P1)

Invariants I01–I10 (§3) were mapped to concrete counterexamples before production edits:

| Risk | Counterexample rejected by |
|---|---|
| `open` auto-creates / ignores orphan state | U13, U14, R01, R09 |
| create allocates before commit / split writes | U15, U16, U21, R03 |
| stale version overwritten; name released early | U17, U18, U21, R04 |
| same op id allocates twice after timeout | U20, U22, U23, R05, R08 |
| old view uses latest / name-reuse substitution | U24, U25, R02, R06 |
| routing normalizes UTF-8 or depends on name/schema | U03, U04, U05, R02, R08 |
| schema identity from Rust tags; lost v1 | U06–U09, U19, R02 |
| wrong namespace/native id/lease/version accepted | U10–U14, U24, R06, R09 |
| deadline restarted per call; lost reply promoted | U22, U23, U27, R10 |
| mTLS/RBAC bypass; fake or skipped real test | U28, R07, QA01–QA10 |
| required etcd job omitted / skipped counted as pass | QA04–QA09, H01–H03 |

Independent literal oracles were authored independently in Python
(`hashlib`/`struct`) and appear in Appendix A of the plan and in the Rust tests:
core descriptor + SHA, all five `QCAT` records, create/rename command digests, and
the eight-key routing table for N ∈ {1,3,16,1024}.
