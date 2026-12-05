# D02 command receipts (exact)

```bash
# P0
git fetch origin main --prune; git rev-parse HEAD; git rev-parse origin/main
gh pr view 148 --repo yduchesne/quervant --json state,mergedAt,mergeCommit,headRefOid
rustc --version; cargo --version; python3 --version; cargo llvm-cov --version

# Dependency resolution (one authorized unlocked metadata call)
cargo metadata --format-version 1 --manifest-path crates/quervant-distributed/Cargo.toml

# Build prerequisite
cargo fetch --locked
export PROTOC="$(python3 tests/etcd/protoc-path.py)"; "$PROTOC" --version

# Focused + full
cargo test --locked -p quervant-distributed --lib catalog::
cargo test --locked -p quervant-distributed --test catalog_contract
cargo test --locked -p quervant-distributed --all-features
bash tests/etcd/run.sh

# Q02
cargo fmt --all -- --check
cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --locked -p quervant-distributed --all-features --no-deps
python3 -m unittest discover -s tests/qa -p 'test_*.py' -v
bash -n tests/etcd/install-fixture.sh tests/etcd/run.sh
python3 -m py_compile tests/etcd/protoc-path.py

# Q03 (merged coverage group)
cargo llvm-cov clean --workspace
cargo llvm-cov --locked -p quervant-distributed --all-targets --all-features --no-cfg-coverage --no-report
cargo llvm-cov --locked -p quervant-distributed --all-features --test catalog_etcd --no-cfg-coverage --no-report -- --ignored --test-threads=1
cargo llvm-cov report --workspace --locked --json --summary-only --output-path "$EVIDENCE/d02-coverage-summary.json"
python3 tests/qa/check_coverage.py --root "$PWD" --report "$EVIDENCE/d02-coverage-summary.json" --package quervant-distributed

# Q05 (whole-PR routing via synthetic merge)
git -c user.name='D02 QA' -c user.email='qa@example.invalid' commit-tree "$TREE" -p "$BASE" -p "$TESTED_D02" -m 'D02 routing fixture'
python3 tests/qa/classify.py --root <merge-wt> --event-name pull_request --event-path <event> --expected-head "$MERGE_FIXTURE" --github-output <out>
```

All results are recorded in `implementation-and-verification.md`. No threshold, exclusion,
assertion or test was weakened, and no downstream D03+ package was started.
