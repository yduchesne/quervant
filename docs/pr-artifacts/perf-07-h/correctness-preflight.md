# PERF-07-H correctness preflight

## H01–H14 traceability

| ID | Implementation | Evidence |
| --- | --- | --- |
| H01 | metered v2 parser accumulates a row only after authoritative validation; publication only with the complete verified owner | B01, B02.6 |
| H02 | optional bounds metered by actual retained capacity, released with the owner; refusal keeps base owner | B02.1/B02.4 |
| H03 | `KeywordSortBlockView` only from borrowed geometry; field slice once; persisted `block_docs` | B01.1/B01.2, Q03.5 |
| H04 | one cached Ordinary/Rejected per physical block; only strictly-worse full-heap Single-only blocks reject | Q01, Q02.1/Q02.4, B03 |
| H05 | local endpoints translated through the actual `SegmentOrdinalMap`; ascending raw-key tie-break unchanged | Q02.2, Q04.4 |
| H06 | H-on/H-off complete response, score, token and held-PIT equality | Q01, Q03, Q05, Q08 (differential). I01 and RF01 exercise public results against the literal oracle |
| H07 | authoritative EOF, exact totals, ledger releases, phases | Q03, Q05, Q06 |
| H08 | hash audit, exact duplicate policy and ordinal audit for proven losers | Q04.1/Q04.2 |
| H09 | maximum-length logical admission refuses only H; ordinary row keeps the same typed error | B03, Q02 |
| H10 | saved candidate errors lose to primary/binder failures; tail is held | Q05 L10, Q06 |
| H11 | only the admitted F strict route uses H; CountOnly/siblings keep contracts | Q07 |
| H12 | commit/refresh/compaction do not mutate held bytes or PIT responses | Q08, I01, RF01 |
| H13 | actual ordinary preparations decrease (384/512, 192/256, 128/257) | Q01, Q03, Q05 |
| H14 | completion distinguishes artifact existence, execution, pass and topology | this directory |

## Fixed counterexample answers (from §6)

1. **Equal block endpoint but a lexically smaller incoming key** — ordinary path;
   Q02.2 proves the incoming key wins.
2. **A term's 128th posting is physical document 254** — H uses physical column
   ids; Q03 asserts the F-block/H-block crossing.
3. **A dead/nonmatching row carries the best rank or MultiOne** — the physical
   bound is conservative; mixed state makes the block ordinary (Q02.4/Q03.4).
4. **Segment B local ordinal 0 denotes `z` while A's worst shared rank is 1** —
   B translates to shared rank 3 for descending (Q04.4).
5. **A losing range contains a retained duplicate** — the exact duplicate policy
   still runs (Q04.1/Q04.2).
6. **A losing Single term exceeds the logical decode budget** — the maximum proof
   declines and the ordinary row exposes the same error (B03/Q02).
7. **Candidate128 fails, then decoder257 or the binder cancels** — primary/binder
   cancellation wins (Q06).
8. **Candidate byte reservation fails, then the primary scanned/byte cap fails** —
   the primary typed error wins (Q05).
9. **Optional H allocation fails after reserving allowance, then corruption is
   found** — bounds drop and the authoritative error remains (B02.6).
10. **The heap becomes full midway through a block** — the cached Ordinary stays
    ordinary until the next physical block (Q02.1 K128).
11. **Another request/PIT holds geometry after a temporary reader drops** — the
    owner-borrowed lifetime remains valid (B01.3/Q08/I01/RF01).
12. **Terminal QA green but a negative row missing** — readiness is false.

## Source/formulation notes

- The authoritative writer path `index/support::build_segment` currently builds
  with `SegmentBuilder::new` defaults and therefore does **not** apply
  `IndexLimits::segment_limits().block_docs_default()` to a fresh commit. Library
  fixtures build real segments directly with `SegmentBuilder::with_block_docs`, and
  local compaction already honours `block_docs_default`. This is recorded as D03
  evidence and does not change the correctness design. The reviewer-amended
  fixtures commit a sentinel row, delete it, and compact once to obtain genuine
  128-row persisted geometry; the compacted K1 descending probe then exercises
  the public pages through Q08, I01 and RF01.
- All expected values are input-derived; no expected value is read from a
  production comparator, decoder, counter or sort key.
