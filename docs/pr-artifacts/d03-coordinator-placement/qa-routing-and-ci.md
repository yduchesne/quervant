# D03 QA, routing and CI

## Canonical whole-PR routing proof

The classifier was run on a synthetic merge commit with ordered parents
`[BASE, TESTED_D03]` and the exact tested tree:

```
BASE      = 8d8e395581fbaaf11b07a1f5c00bd6339a163665
TESTED_D03= 55808edf9a01c82eca9b7aafc7920f10ddd072f2
tree      = cc812f35ac7c782b9e219eb281d078e464a59a59
fixture   = 5d5dc4e6c5908f65711420814eb95be27e3d9684
parents   = 8d8e3955... 55808edf...
```

`tests/qa/classify.py --event-name pull_request --expected-head <fixture>`
exited `0` and produced:

```
scope=FULL
reason=OTHER_PATHS
```

The complete delta is the 26 allowlisted D03 paths (new `control` production,
test and real-fixture files; the narrow D02 bridge/helper changes; D03 docs,
runner/validator and QA). No production selector, workflow, job, guard,
dependency, lock or protected crate path changed. No scope downgrade, skip or
forced classifier input was used.

## Existing required job

`etcd-catalog` keeps its identity and `RPC`/`FULL` guard. It now runs, in order:

1. the existing D02 ordinary real test (`catalog_etcd`);
2. the unchanged `validate_log` D02 roster validator;
3. the new D03 real test (`control_etcd`) under `QUERVANT_D03_REAL_ETCD=1`;
4. the independent `validate-control-log.py` roster validator.

`set -euo pipefail` remains; there is no skip, option bypass, `continue-on-error`
or alternate suite selection. If D02 fails, D03 does not run. If D03 or its
validator fails, the required job fails. The ordinary `workspace` job still
ignores both real suites (verified by QA06).

## Hosted status

Hosted CI evidence is **pending**: no pull request was opened or pushed as part
of this local qualification. The required hosted gates remain `scope`,
`workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework` and the `rust` aggregator, exactly as before. The
expected routing is `FULL`, so all seven jobs are expected to be selected. This
record does not claim a hosted PASS and does not mark the work package DONE
before independent review/merge.
