# D03-F2 commands and coverage

TESTED_F2: `2139217e7845dadf123067a895dfe1478e94517d` (tree `ca80a8a9bec8bbb9358e49b102d55e2c62c0ab3f`).

- `cargo test -p quervant-distributed --lib`: **267 passed**.
- `cargo clippy --locked -p quervant-distributed --all-targets --all-features -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- `RUSTDOCFLAGS='-D warnings' cargo doc …`: clean.
- QA discovery: **108 passed**.
- Real D03: `D03_REAL_ETCD_GATE_PASS parents=6 members=20`.
- Real D02: `D02_REAL_ETCD_GATE_PASS parents=10 children=25`.

One merged affected-package coverage group (ordinary + D02 real + D03 real,
fresh owned target):

```
COVERAGE_PASS package=quervant-distributed lines=14158 covered=13291 percent=93.8763
```

D02 real 10/10 in 23.47 s; D03 real 6/6 in 110.04 s. No exclusion or threshold
change.
