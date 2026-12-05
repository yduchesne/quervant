# D02-F3 decisions

| Rule | Trigger | Action |
|---|---|---|
| M02 | only the pre-recorded untracked `perf-06-b` path, byte-identical | preserved, never staged |
| M03 | START == planned, no competing source commits | adopted actual START |
| M08 | test-harness/clippy defects inside the allowlist (collapsible `if`s, `too_many_arguments` grouping, `get().is_none()`, complex type, unused fixture accessor, and a fabricated `ReadyAt(true)` success) | narrow test-only corrections, no suppressions |
| M07-adjacent (rejected) | R03 assumed beta=id2 / gamma=id3, but the loser's retry allocates the *next* id, so ids depend on commit order | corrected the **test** to derive the id from the receipt (the intended oracle was preserved); confirmed stable over 5 consecutive runs |
| **M19 (HARD STOP, scoped)** | U04f prescribes `LimitExceeded` for a synthetic schema version 1024; accepted production returns `InvalidInput` via `SchemaVersion::checked_next` → `SchemaVersion::new(1025)` | **Not relabelled, production not changed.** U04f's schema-cap subcase is recorded BLOCKED; every other F3 row is implemented and passing. Smallest decisions: (a) authorise a one-line production mapping change in a separate reviewed PR, or (b) amend the oracle to `InvalidInput`. |

Because M19 is open, the §6 readiness predicate is false: the terminal merged
coverage group and the full roster validator were deliberately **not** run, and no
`READY`/acceptance claim is made.
