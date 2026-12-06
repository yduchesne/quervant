# D03-F2 QA, routing and CI

- BASE `8d8e395581fbaaf11b07a1f5c00bd6339a163665`
- TESTED_F2 `2139217e7845dadf123067a895dfe1478e94517d` tree `ca80a8a9bec8bbb9358e49b102d55e2c62c0ab3f`
- Synthetic ordered-parent fixture `1ca56a2c5bff2c84ff157f0e6f72dc0bb69fd0d2`, parents `[BASE, TESTED_F2]`.
- `tests/qa/classify.py` exit 0: `scope=FULL`, `reason=OTHER_PATHS`.
- The delta is the F2 allowlist (control backend/codec/driver/store/tests,
  `control_etcd.rs`, fixture/proxy, normative D03 doc); no selector, workflow,
  job, installer, validator, classifier, manifest or protected-crate change.

The existing required `etcd-catalog` job still runs `tests/etcd/run.sh` D02 then
D03 with both independent validators. Hosted final evidence is reported in the
PR #150 comment after the FINAL_F2 push; no status-only commit.
