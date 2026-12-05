# D02 QA routing

- `tests/qa/classify.py` is **unchanged** (byte-identical); catalog and `tests/etcd`
  paths are already `OTHER` → `FULL`.
- `tests/qa/check_gate.py`: `etcd-catalog` inserted immediately after `workspace`;
  literal selection `DOCS=False, RPC=True, BENCHMARK=False, FULL=True`.
- `.github/workflows/ci.yml`: new `etcd-catalog` job (`needs: scope`, guard
  `RPC || FULL`), vendored `PROTOC` prep step added to `workspace` and `etcd-catalog`,
  aggregator `rust` needs extended. No trigger changes; no duplicate full suite.
- Whole-PR synthetic merge: ordered parents `[1a9a3002…, 56e94922…]`, tree
  `3eaffdaf…`; classifier emitted `scope=FULL`, reason `OTHER_PATHS`, complete delta.
- QA unit suite: 95 tests PASS, including new independent literal-table, guard, roster
  and `D02AdmissionTests` (catalog → FULL) proofs.
