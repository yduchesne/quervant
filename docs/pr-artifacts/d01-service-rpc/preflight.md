# D01 preflight — baseline admission (S1 / B01–B03)

**Disposition at admission:** ADMITTED. Matrix rule `D02` applied (fresh main with the
accepted predecessor); the earlier `D01` HARD STOP was cleared by the maintainer after
PR #147 merged.

## B01 source and branch identities

| Item | Value |
|---|---|
| Delivery branch | `dev/distributed-d01-service-rpc` (created fresh from `origin/main`) |
| `BASE` (`origin/main`) | `42cee207737f6c6f3680e90615fbda71bfaa93a3` |
| `BASE_TREE` | `aa2107bd774aa759e93a70001688db797722a5d5` |
| PR #146 (single Rust toolchain) | MERGED, merge commit `b36a219fc3f53ebbb301dfd9412201318cd61622`, head `d468353316f814798d31e07fcc1aeaf0b2f6a695` |
| PR #147 (PRE-D01-QA) | MERGED, merge commit `42cee207737f6c6f3680e90615fbda71bfaa93a3`, head `bde97446f32e93255a37f8b02136d8dfd7e919d4`, tree `aa2107bd774aa759e93a70001688db797722a5d5` |
| `git merge-base --is-ancestor bde9744 BASE` | true |
| `BASE` tree vs #147 head tree | equal (`aa2107bd774aa759e93a70001688db797722a5d5`) — the merge brought exactly the reviewed candidate |
| F1 fix present in `BASE` | `tests/qa/classify.py` discards `KIND_DOCS` before the additive-lock branch (lines 333, 663) |
| PRE-D01-QA infrastructure present in `BASE` | `docs/QA_EXECUTION_POLICY.md`, `tests/qa/{classify,check_gate,check_coverage,check_docs,test_*}.py`, change-aware `.github/workflows/ci.yml` |
| Required status context | `rust` (read-only ruleset `24886640` inspection: `required_status_checks=[rust]`) |

PR #147's selected hosted checks at the reviewed head were all `pass`
(`scope`, `workspace`, `rust`, `rustfs`, `benchmark-adapter-contract`,
`python-benchmark-framework`, `comparative-smoke`); `comparative-full-correctness` was
`skipping` by design.

No branch, rule, protection setting, or other PR was modified. The pre-existing
untracked user file `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` in the main
working tree was left untouched.

## B02 environment

```
rustc 1.98.1 (48a229cea 2026-09-01)
cargo 1.98.1 (797e8a9bc 2026-08-05)
rustup active toolchain: 1.98.1-x86_64-unknown-linux-gnu (overridden by rust-toolchain.toml)
cargo-llvm-cov 0.9.1
Python 3.12.3
git version 2.43.0
cc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0
loopback bind 127.0.0.1:OS-assigned: OK
disk: 415G used of 1007G (44%)
```

`python3 tests/toolchain/check_policy.py` → `QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16`.
No first-party `rust-version` declaration. One pinned compiler only; no older-compiler run.

## B03 source audit

- `git grep` for `tonic|prost|grpc|peer_certs|CancellationToken|TaskTracker|ResultStream|RequestContext`
  over `.rs/.toml/.proto/.yml/.py` found **one** hit only:
  `crates/quervant-core/tests/pr08_integration.rs` asserts that `"tonic"` is *not* in the
  core dependency closure. No pre-existing RPC implementation, `build.rs`, or `.proto`
  exists in the workspace. Every `monotonic` substring match was a false positive.
- `quervant-distributed` at `BASE` contains only `core_project_name()` and its unit test.
- Core/objectstore manifests, features and graphs are untouched (see Q01).
- Baseline graphs recorded in the external evidence directory:
  `core-default-before.txt`, `core-all-before.txt`, `dist-before.txt`, `packages-before.txt`
  (221 package records), `metadata-before.json`.

## I01–I11 mapping and explicit counterexamples

| Invariant | Counterexample considered | Where falsified/proved |
|---|---|---|
| I01 core standalone | A distributed-only dependency leaking into `quervant-core`'s normal graph | `core-default`/`core-all` trees are byte-identical before/after (Q01) |
| I02 no transport types in domain | A Tonic/Prost type in `service::types` | `service` imports no `tonic`/`prost`/`wire`; `rpc` is the only wire mapper |
| I03 verified leaf identity | A caller supplying `principal`/`caller-role` metadata and being admitted | `n03` (metadata spoofing stays Forbidden), `u04`, `u05` |
| I04 no downgrade | A successful prior `Negotiate` making a later unsupported call pass | `n06`, `n07` (rejections with unchanged dispatch counts) |
| I05 typed errors only | A framework `OK` or opaque status promoted to a typed success | `u13`, `u31`, `w02`, `n05` (unknown RPC = UNIMPLEMENTED, no detail) |
| I06 deadline/cancel/shutdown | A blocked producer outliving its deadline or a post-shutdown spawn | `u17`, `u19`, `u23`, `n14`, `n15`, `n16` |
| I07 bounds | Whole-transcript materialization for a non-reading client | `u20`, `u21`, `n10`, `n12`, `n17`, `n18` |
| I08 exact transcript | Missing/extra terminal frame accepted as success | `u26`–`u28` via client state machine, `n11`, `n14`–`n16` |
| I09 real process boundary | In-process fake server substituted for the real transport | Every `n*` test spawns a distinct OS process (real PIDs asserted) |
| I10 scope/lock discipline | An existing package upgraded or a frozen path edited | Q01 `FROZEN_PATHS_UNCHANGED`, 0 removed/changed lock records, Q05 scope |
| I11 redaction | PEM/private key/principal/marker text reaching status or child output | `u32`, `n19` (both tests), plus structured `Debug` redaction unit `u32` |

Statuses: all observation gates PASS. No gate required a maintainer decision after
admission.

## Known unresolved inputs

- RustSec advisory data was fetched read-only from `rustsec/advisory-db` instead of
  using a repo-local `cargo audit` (none is installed); see `dependency-audit.md`.
- Hosted CI results are recorded separately in `ci-results.md`.
