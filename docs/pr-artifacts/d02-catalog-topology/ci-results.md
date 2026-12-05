# D02 CI results

Local (`TESTED_D02 = 56e9492205b0e634c3e87057e7d20f46e25cb797`):

- fmt / clippy (`-D warnings`, all targets/features) / docs (`-D warnings`): PASS
- `cargo test -p quervant-distributed --all-features`: 164 lib, 6 catalog_contract,
  17 rpc_contract, 32 rpc_process (+1 D01 ignored), 10 catalog_etcd ignored — PASS
- `bash tests/etcd/run.sh`: 10/10 real etcd PASS
- QA unittest: 95 PASS
- merged coverage `quervant-distributed`: 94.11% PASS
- whole-PR classifier: `scope=FULL` / `OTHER_PATHS`

Hosted: **pending** — the PR is opened as a draft; the selected jobs are
`scope`, `workspace`, `etcd-catalog`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework` and the required `rust` aggregator. Hosted results will be
recorded in the PR description/comment (not by repeated status commits).
