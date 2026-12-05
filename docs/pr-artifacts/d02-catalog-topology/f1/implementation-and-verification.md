# D02-F1 implementation and verification

- `TESTED_F1` = `81fbe18c8008741d72e2bf946c7fb1d668479117`
- `TESTED_TREE` = `59b6b73167b50f74d61f84d571a3e13f2c22075e`
- `BEYOND`: unchanged `BASE`/`START`; delta is the allowlisted catalog sources +
  `tests/catalog_contract.rs` + `docs/distributed/D02-CATALOG-TOPOLOGY.md`.

## Local gates at TESTED_F1

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy -p quervant-distributed --all-targets --all-features -D warnings` | PASS |
| `RUSTDOCFLAGS=-D warnings cargo doc -p quervant-distributed --all-features` | PASS |
| `cargo test -p quervant-distributed --all-features` | 174 lib (incl. 10 F-U), 6 contract, 17 RPC contract, 32 RPC process (+1 D01 ignored), 10 real-etcd ignored |
| `bash tests/etcd/run.sh` | 10/10 real etcd v3.6.17 PASS |
| `python3 -m unittest discover -s tests/qa` | 95 PASS |
| Merged local coverage (`quervant-distributed`) | **9290/9843 = 94.38%** ≥ 85% |
| Core/objectstore/distributed dependency graphs vs START | identical |
| Frozen paths (core, objectstore, root manifest, toolchain, D01, `classify.py`, `check_gate.py`, workflows) | unchanged |

## Not yet done (explicit)

Expanded R01–R10 subcases with 25 owned child receipts, the direct etcd-client raw
MVCC oracle, the `run.sh` log validator + `tests/qa/test_workflow.py` runner tests,
and F-U06/U11/U12/U13/U14/U16 remain. See `correctness-admission.md`.
