# D01-F2 command receipts

Fenced TSV. Raw logs, coverage JSON and the pre-implementation inventory stay in the
per-run external evidence directory outside the repository; `log-hashes.md` records
their SHA-256. All commands used Rust 1.98.1 via the pinned `rust-toolchain.toml` and
`--locked`.

```tsv
gate	phase	source	argv	topology	exit	result	receipt
P0	P0	2f5085aad6a2579654604bf7f978b7e4a12646d6	git fetch/merge-base/gh pr view 148/diff proofs	host	0	PASS (M02 benign advance admitted)	p0-env.txt
P0	P0	2f5085aad6a2579654604bf7f978b7e4a12646d6	cargo metadata --locked --format-version 1	host	0	PASS	p0-metadata.json
P0	P0	2f5085aad6a2579654604bf7f978b7e4a12646d6	3x cargo tree --locked (core default/all-features, distributed, features)	host	0	PASS (identical to Q2-01 receipts)	p0-core-default.txt etc.
P1	P1	2f5085aad6a2579654604bf7f978b7e4a12646d6+new tests only	cargo test --locked -p quervant-distributed --lib f2_s	host	101	EXPECTED RED: (1,0) vs (1,3)	f2-expected-red.txt
P2	P2	2f5085aad6a2579654604bf7f978b7e4a12646d6+edit	cargo test --lib f2_s	host	0	FAILED receipt capture: 2 tests, (0,0) index bug in new test	f2-focused.txt
P2	P2	2f5085aad6a2579654604bf7f978b7e4a12646d6+edit	cargo test --lib f2_s	host	0	PASS after narrow test correction (M06/M03)	f2-focused.txt
M03	P2-P4	2f5085aad6a2579654604bf7f978b7e4a12646d6+edit	cargo test --lib f1_s10_... -- --exact	host	0	ZERO selected (needs fully qualified symbol)	f2-focused.txt
M03	P2-P4	2f5085aad6a2579654604bf7f978b7e4a12646d6+edit	cargo test --lib f2_c01_... -- --exact	host	0	ZERO selected (needs fully qualified symbol)	f2-focused.txt
P2-P4	P2-P4	2f5085aad6a2579654604bf7f978b7e4a12646d6+edit	3x exact/prefix focused commands	host	0	PASS (1, 1, 7, 26, 1, 1)	f2-focused-corrected.txt
Q2-01	P6	741da1151ced6190dbf49176ea1bf399abdd64ac	rustc/cargo/rustup + check_policy.py + metadata + diff/diff-check + 4x cargo tree	host	0	PASS (4 changed paths, frozen paths and graphs identical)	q2-01.txt
Q2-02	P6	741da1151ced6190dbf49176ea1bf399abdd64ac	cargo fmt --all -- --check; clippy -D warnings; RUSTDOCFLAGS=-D warnings cargo doc	host	0	PASS	q2-02.txt
Q2-03	P6	741da1151ced6190dbf49176ea1bf399abdd64ac	cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85	host + instrumented children	0	PASS attempt 1 (log capture truncated by own tail)	q2-03-attempt1-truncated-log.txt
Q2-03	P6	741da1151ced6190dbf49176ea1bf399abdd64ac	same command, full capture	host + instrumented children	0	PASS 95.8478% (6625/6912); 133+17+32 executed, 1 ignored	q2-03.txt
Q2-03	P6	741da1151ced6190dbf49176ea1bf399abdd64ac	cargo llvm-cov report --summary-only + check_coverage.py + full JSON	host	0	PASS (COVERAGE_PASS)	f2-coverage-summary.json / f2-coverage-lines.json
Q2-05	P6	741da1151ced6190dbf49176ea1bf399abdd64ac	python3 tests/qa/classify.py --event-name pull_request --expected-head 1e52b6f6d2e9bf84c090089bf967abac54a6451e	merge fixture worktree	0	PASS scope=FULL, reason=LOCK_UNPROVEN	f2-scope.out
```

Plan SHA-256 (supplied == committed copy): `afd221b4cf3768a70ba892f4f255971353ebe92507e3af1275088b61e05c83e0`.
Base identity for Q2-01/Q2-05: `42cee207737f6c6f3680e90615fbda71bfaa93a3`.
