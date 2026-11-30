# PERF-07-D measured values

All values come from final `-f2`/`qa*` receipts on TESTED_D
`1c7e0ddb2942432c37eccb6c11d057320a313837`.

## Inventories

- Default library: 1284 listed / 1283 normal passes + 1 existing ignored.
- All-feature library: 1326 listed.
- Physical target: 18 bodies.
- Real RustFS target: 5 bodies.
- Exactly 16 fully-qualified names contain `perf07d_`.

## RED and R01

- RED_D first failure: exit 101, one selected/one failed, tuple `(1,1,3)` vs
  `(0,0,0)`.
- Final R01: PASS; seven-element score activity `(0,0,0,0,0,0,0)`; one exact
  strict-df helper call; one strict route; no certificate attempt/deferred route.

## Q05 cancellation

The test measures P per mode at runtime and sweeps `1..=P` in normal and
forced-C-local regimes, then `P+1` success, two pre-cancelled attempts and one
final recovery. P is asserted in `1..=4096`; exact measured P values are in the
`d-serial-f2`/`d-parallel-f2` output only when the test prints them (it does not
print P by design). Attempts are exactly `34 + 2*(P_NoScores + P_CountOnly)`.

## B01 response bytes

`F = size_of::<FieldValues>()`; `R = 1747 + 18F`. The test measured the host F,
asserted exact success at R, exactly slot 5 failing at R-1 with
`BudgetExceeded { kind: BatchResponseBytes }`, and full recovery. Private
`execute_slot` retained bytes equalled the independently computed
`response_bytes` for the NoScores and CountOnly+aggregation slots and released
to zero.

## Real boundaries

- I01: 28 NoScores + 16 CountOnly + 3 Legacy = 47 successful searches; 73
  per-hit checks; 12 NoScores + 3 Legacy continuation checks; 1 stale rejection.
- RF01: 20 NoScores + 16 CountOnly + 3 Legacy = 39 successful searches; 27
  per-hit checks; 4 NoScores + 1 Legacy continuation checks; provider repeat
  pairs `1->1`, `2->2`, `1->1`; 1 stale rejection.

## Coverage

| Mode | Lines total | Missed | Lines % | Regions % | Functions % | Branches |
|---|---:|---:|---:|---:|---:|---|
| Default | 88,995 | 5,240 | 94.11% | 94.41% | 88.91% | unmeasured |
| All features | 90,505 | 5,655 | 93.75% | 94.13% | 88.73% | unmeasured |

## QA18

Deterministic pre-existing failure: `--locked` standalone probe refuses to
normalize a stale lockfile. Reproduced on BASE_D with `cargo metadata --locked`
(exit 101). No lockfile/manifest edit was made.

## Superseded receipts

`inventory-*`, `d-serial`, `d-parallel`, `b-regression`, `c-regression`,
`physical`, `rustfs-d` and `rustfs-regression` without the `-f2` suffix are
superseded by the `-f2` receipts after the final RF01 test-source change.
The failed first `rustfs-d` receipt is retained and classified as an introduced
test-schedule defect fixed before TESTED_D.
