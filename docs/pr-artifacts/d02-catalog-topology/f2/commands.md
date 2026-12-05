# D02-F2 command receipts

```bash
# P0
git status --porcelain=v1 --untracked-files=all
git fetch origin main dev/distributed-d02-catalog-topology
git switch dev/distributed-d02-catalog-topology && git merge --ff-only origin/dev/distributed-d02-catalog-topology
gh pr view 149 --json number,state,isDraft,headRefOid,baseRefOid
rustc --version; cargo --version; python3 tests/toolchain/check_policy.py
cargo fetch --locked
export PROTOC="$(python3 tests/etcd/protoc-path.py)"; "$PROTOC" --version

# focused development
cargo test --locked -p quervant-distributed --lib d02_f1_
cargo test --locked -p quervant-distributed --lib d02_f2_
cargo test --locked -p quervant-distributed --lib catalog::
cargo test --locked -p quervant-distributed --test catalog_contract
python3 -m unittest discover -s tests/qa -p 'test_workflow.py' -v

# Q1/Q2
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
bash -n tests/etcd/install-fixture.sh; bash -n tests/etcd/run.sh
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v

# Q3 (single merged group, real etcd, fresh owned target)
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1 --nocapture --color never
bash -c 'source tests/etcd/run.sh; validate_log "$1"' bash <real.log>
cargo llvm-cov report --workspace --locked --json --summary-only --output-path <summary.json>
python3 tests/qa/check_coverage.py --root "$PWD" --report <summary.json> --package quervant-distributed

# Q5 (whole-PR synthetic merge)
git commit-tree <TESTED_F2 tree> -p <BASE> -p <TESTED_F2> -m 'D02 F2 QA routing fixture'
python3 tests/qa/classify.py --root <merge-wt> --event-name pull_request --event-path <event> --expected-head <merge> --github-output <out>
```

Full stdout/stderr logs, the coverage JSON and the real-suite log are retained in the
owned external evidence directory (not committed).
