# D03-F2 decisions

| Rule | Trigger | Action |
|---|---|---|
| M04 | `Interest` re-export / keep-alive API shape | Retained F1 mechanical adaptations; no semantic change. |
| M07 | F1 fixture expected synthetic native in literal T0/S0 | Built expected vectors from the actual fixture native. |
| M08 | `BeforeTxn` returned a sanitized error, which the Store classified as ambiguous | Return the actual false reply so a verified compare-false maps to `Conflict`. |
| M08 | U04 two-index fixture used the synthetic name `alpha` for an index seeded as `index0` | Used the existing canonical name; no oracle change. |
| M08 | `Target per-node boot1` prevented two readers on one node in the pruning fixture | Used `boot2` as the prescribed capacity; no scheduler change. |
| M11 | Zero-header Range expected WrongCluster under F1 | F2 §3.3 explicitly reclassifies zero native/revision as `Unavailable`; updated the assertion. |

## Residual / unclaimed F2 rows

The following prescribed refinements were not fully implemented before freeze:
full exact raw-delta helper on every real transition, R01 loser-term equality,
R03 held-relay probe and pre-partition original-S comparison, R04 fresh
survivor-only product handles, R05 receipt capture, R06 same-incarnation renewal
between denial groups, and several remaining original U02/U08/U13/U24–U32
subcases. They remain individually unclaimed; family-level green results are not
presented as closure. No product redesign or weakened oracle was used.
