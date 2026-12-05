# D01-F1 command receipts

Fenced TSV. Raw logs, coverage JSON and child traces stay in the per-run external
evidence directory (outside the repository); `log-hashes.md` records their SHA-256.
All commands ran with Rust 1.98.1 via the pinned `rust-toolchain.toml`.

```tsv
gate	phase	source	tested_tree	argv	topology	exit	result	receipt	sha256
P0	P0	26b65672166f6602e82f08ec4823db00d3d71271	f231cfcb850fcbedb7cdd1ac8ebda13f989ca5dc	git fetch/rev-parse/merge-base/gh pr view 148	host	0	PASS	p0-env.txt	a82d362184cea53acd9178f710f0068cd93da7b80a34a126cea77d86f93991e1
P0-lib	P0	26b65672166f6602e82f08ec4823db00d3d71271	f231cfcb850fcbedb7cdd1ac8ebda13f989ca5dc	sed tokio-1.53.3/src/time/timeout.rs	host	0	PASS (inner-first)	p0-tokio-timeout.txt	9fa83548e6559e2a195c5154f7f519932a6856ce98be2f86e10f38947170bd25
P0-lib	P0	26b65672166f6602e82f08ec4823db00d3d71271	f231cfcb850fcbedb7cdd1ac8ebda13f989ca5dc	grep tonic Streaming/Unpin/message	host	0	PASS (Stream+Unpin)	p0-tonic-streaming.txt	b9d261487437aebf0b723ad79908a5b8c7aa23c1dc426dc02b4d389df206f161
P0-lib	P0	26b65672166f6602e82f08ec4823db00d3d71271	f231cfcb850fcbedb7cdd1ac8ebda13f989ca5dc	sed tonic Server::tls_config + TlsAcceptor::new	host	0	PASS (eager)	p0-tonic-acceptor-new.txt	8dca5ec89d9e0c5273d84b36151a68253ba34b8a955df6f799fdeadb8a07411f
P0-lib	P0	26b65672166f6602e82f08ec4823db00d3d71271	f231cfcb850fcbedb7cdd1ac8ebda13f989ca5dc	sed tonic serve_internal	host	0	PASS (signal/drain)	p0-tonic-serve-drain.txt	23fae33db24953b98527da8546c674c23639856eb16de932f9a9841756ec120d
P0-lib	P0	26b65672166f6602e82f08ec4823db00d3d71271	f231cfcb850fcbedb7cdd1ac8ebda13f989ca5dc	grep tracing-core Subscriber/Visit/Interest	host	0	PASS	p0-tracing-api3.txt	7e1b3fce653e363fa8483309f6c9bfdfebc74c1d9113b3a8202d07583fe867a8
P2-P5	P2-P5	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	cargo test --locked -p quervant-distributed --lib	host	0	PASS (125)	qf03.txt	364a841e434005239732e43b97c39c5a88cde00e9a7266e55b0827f0484c4db9
P2-P5	P2-P5	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	cargo test --locked -p quervant-distributed --test rpc_contract	host	0	PASS (17)	qf03.txt	364a841e434005239732e43b97c39c5a88cde00e9a7266e55b0827f0484c4db9
P2-P5	P2-P5	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	cargo test --locked -p quervant-distributed --test rpc_process -- --test-threads=1	host + child processes	0	PASS (32 executed, 1 ignored)	qf03.txt	364a841e434005239732e43b97c39c5a88cde00e9a7266e55b0827f0484c4db9
QF01	P7	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	rustc/cargo/rustup + check_policy.py + git diff --check/--name-status/--exit-code + cargo metadata + 3x cargo tree	host	0	PASS	qf01.txt	71a93686897ec96025a7e8eb493b464d3fcec789617934fef66d6aa05a33e676
QF02	P7	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	cargo fmt --all -- --check; clippy -D warnings; RUSTDOCFLAGS=-D warnings cargo doc	host	0	PASS	qf02.txt	3dbb68b2ed7021cc83c4be276ab2df197ab5802c28ddca60e1fb2ebcee5a0b64
QF03	P7	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	cargo llvm-cov -p quervant-distributed --all-targets --all-features --no-cfg-coverage --fail-under-lines 85	host + instrumented children	0	PASS (95.5501%)	qf03.txt	364a841e434005239732e43b97c39c5a88cde00e9a7266e55b0827f0484c4db9
QF03	P7	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	cargo llvm-cov report --workspace --locked --json --summary-only + check_coverage.py	host	0	PASS (COVERAGE_PASS)	f1-coverage-summary.json	b15947282f5b52d0557bc689e7517c5db748a6a6cdfa5e72ed3ab06443ca3672
QF03	P7	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	cargo llvm-cov report --workspace --locked --json	host	0	PASS	f1-coverage-lines.json	60cf0f03f841baae8be7b4103af762137c4c0461fee8e04d8d0cb131dc0ff789
QF05	P7	342c2f229e3501c5597e5d32bc602a9e7bec5ceb	afeb2e24d81056ff2ebc937abdecb2037849f848	python3 tests/qa/classify.py --event-name pull_request --expected-head 22886bc50beed026439240ada317888ef4f0807a	merge fixture worktree	0	PASS (scope=FULL, LOCK_UNPROVEN)	f1-scope.out	fd63e2814f7f4e227ccdb126c660f2bdbccdc30fcb5d18656e4650e3de172a4e
```

Base identity for QF01/QF05: `42cee207737f6c6f3680e90615fbda71bfaa93a3`.
