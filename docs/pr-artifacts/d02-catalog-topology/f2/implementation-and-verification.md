# D02-F2 implementation and verification

- `TESTED_F2` = `287db56f50d733c583c284d600bb4500e9da5a26`
- `TESTED_TREE` = `b14f0d4841951a04d9fa6cfe715575fc0ca8e13d`
- `BASE` = `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d`, `START` = `ec08d149b1dd…`
- Delta vs START: exactly `catalog/{codec,etcd,store,tests,types}.rs` (allowlisted).

## Development verification at TESTED_F2 (focused, not terminal acceptance)

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy -p quervant-distributed --all-targets --all-features -D warnings` | PASS |
| `RUSTDOCFLAGS=-D warnings cargo doc -p quervant-distributed --all-features` | PASS |
| `cargo test -p quervant-distributed --all-features` | **178 lib** (incl. 4 N-U), 6 contract, 17 RPC contract, 32 RPC process (+1 ignored), 10 real-etcd ignored |
| `bash tests/etcd/run.sh` (real etcd 3.6.17) | 10/10 PASS |
| `python3 -m unittest discover -s tests/qa` | 95 PASS |
| Frozen paths (core, objectstore, manifests/locks, toolchain, D01, workflows, classifier/aggregator, protoc helper, real harness/runner, selection.rs, mod.rs, lib.rs) | unchanged |
| Dependency graphs | identical to START |

## Not done

No merged affected-package coverage group was run (correctly withheld: the mandatory
F2 inventory is incomplete). No `validate_log`/F-QA, no expanded R subcases, no
ScriptKv/F-U06/U11–U14/U16. Hosted CI is not F2 acceptance.
