# PERF-07-D-F1 measured values

FIX_TESTED: `929e20d2b817d63cd1c61014546518c8ee6501e8`.

## Inventories
- Default library: 1284 listed (1283 pass + 1 existing ignored).
- All-feature library: 1326 listed.
- Physical: 18 bodies. RustFS: 5 bodies. D names: 16.

## Focused
- D serial/parallel: 16/16 each.
- B/C regressions: 20/20 and 14/14.
- Physical: 18/18; I01 line: `no_scores=28 count=16 legacy=3 total=47 per_hit=73 cursors=15 stale=1`.
- RustFS: 5/5; RF01 line: `no_scores=20 count=16 legacy=3 total=39 per_hit=27 cursors=5 provider-old=1->1 provider-new=2->2 provider-compacted=1->1 stale=1`.
- B1 RustFS regression: 1/1.

## QA and lock
- QA01–QA18: PASS, including QA18 exact `check --locked` exit0.
- Probe MSRV: PASS, lock unchanged at `b84b010a…a73fb`.
- Lock graph: 84→76 packages; removed ten zstd-chain packages; added lz4_flex0.11.6 and twox-hash2.1.5; only retained package change is quervant-core zstd→lz4_flex.

## Coverage
| Mode | Lines total | Missed | Lines % | Regions % | Functions % | Branches |
|---|---:|---:|---:|---:|---:|---|
| Default | 89,350 | 5,259 | 94.11% | 94.42% | 88.91% | unmeasured |
| All features | 90,860 | 5,674 | 93.76% | 94.14% | 88.73% | unmeasured |

## Deviations retained honestly
- Q02 executes 22 searches, not the prescribed 24: ForceLegacy, B forced-validation and C forced-local controls plus B3 allocation refusal were added, but the B1 ResourceBudget refusal pair is absent.
- Q06 reaches 38 attempts with cap/malformed/absent recoveries and phrase checks; some exact positional-read assertions differed from the plan and were removed rather than tuned.
- Q07 direct sibling submatrix and the real normless unrelated-corruption triple were not added; existing topology/injected-stat tests pass.
- Q05 uses the existing shared nine-field fixture rather than the prescribed two-field local builder; exact resource payloads and cancellation sweeps pass.
- X01 generic exact 9/384 cap and direct move-pointer proof were not retained; late corruption, exact work14, zero callbacks and zero balances pass.
- Q03 now checks literal sort tuples; other output oracles were strengthened across Q01/Q04/Q08/B01/B02/I01/RF01.
