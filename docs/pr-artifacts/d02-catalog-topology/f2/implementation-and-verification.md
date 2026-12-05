# D02-F2 implementation and verification

- `TESTED_F2` = `0358fb54ab6d21045b16c04a3392999230cdd5dc`
- `TESTED_TREE` = `0def0dd90fa38b2778e367195da6ab5f440b3a02`
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d`, `START` = `ec08d149b1dd04b7f79e0aebe79e91a847798b71`
- Delta vs START: allowlisted catalog sources/tests, real harness, installer/runner,
  `tests/qa/test_workflow.py`, and the normative catalog/testing docs.

## Local gates at TESTED_F2

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy -p quervant-distributed --all-targets --all-features -D warnings` | PASS |
| `RUSTDOCFLAGS=-D warnings cargo doc -p quervant-distributed --all-features` | PASS |
| `cargo test -p quervant-distributed --all-features` | 185 lib, 6 catalog_contract, 17 rpc_contract, 32 rpc_process (+1 D01 ignored), 10 real-etcd ignored |
| `bash tests/etcd/run.sh` | 10/10 real parents, `D02_REAL_ETCD_GATE_PASS parents=10 children=25` |
| `python3 -m unittest discover -s tests/qa` | 102 PASS |
| Merged live coverage (`quervant-distributed`) | **9322/9855 = 94.59%** ≥ 85% |
| Dependency inputs vs START | byte-identical (no manifest/lock change) |
| Frozen paths (core, objectstore, D01, workflows, classifier/aggregator, protoc helper) | unchanged |
| Whole-PR classifier (synthetic merge `[1a9a3002ca9ee31bc34f386bad3137b7d4d5366d, 0358fb54ab6d21045b16c04a3392999230cdd5dc]`) | `scope=FULL`, `OTHER_PATHS`, 59 paths |

## F1-R closure

See `correctness-admission.md`: R01, R02 and R03 are each closed with source proof
plus executed regressions; the six missing F-U families, the F-U15 integration
variant, the 25-child real harness, the runner roster oracle and F-QA01–06 are
implemented and executed.

## Not claimed

No multi-member quorum/HA/leadership, writer authority, shard publication, physical
deletion, ObjectStore integration, DR-002, retention, index-set authorization or
performance claim. Hosted CI is recorded separately.
