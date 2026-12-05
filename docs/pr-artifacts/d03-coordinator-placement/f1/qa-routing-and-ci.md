# D03-F1 QA, routing and CI

## Routing proof (TESTED_F1)

- BASE `8d8e395581fbaaf11b07a1f5c00bd6339a163665`
- TESTED_F1 `267d8e7ee0941360091aac8a1016b27b3219f8a7` tree `714af58ffde6460ca11554bbf0c8e5591e64c8d0`
- Synthetic ordered-parent fixture `2d22331ef77595031cc5dcd2f5a3ebef5590fe31`, parents `[BASE, TESTED_F1]`.
- `tests/qa/classify.py` exit 0: `scope=FULL`, `reason=OTHER_PATHS`.
- The complete PR delta remains the original D03 paths plus the F1 allowlisted
  control/test/doc paths; no selector, workflow, job, installer, validator,
  classifier, manifest or protected-crate path changed.

## Runner and hosted

The existing required `etcd-catalog` job still runs `tests/etcd/run.sh`,
D02 first and D03 second, with both independent validators. The workflow,
classifier, aggregator, installer and job identity are unchanged. Hosted
evidence is recorded in the PR #150 comment after the current FINAL_F1 push;
no status-only commit is used.
