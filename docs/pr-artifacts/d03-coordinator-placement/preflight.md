# D03 preflight and source identity

- Repository: `yduchesne/quervant`
- Branch: `dev/distributed-d03-coordinator-placement`
- Accepted BASE: `8d8e395581fbaaf11b07a1f5c00bd6339a163665` (tree
  `d760927cae864ff7eda1ac440156c3dfcfea97fa`)
- BASE merge parents: `1a9a3002ca9ee31bc34f386bad3137b7d4d5366d`,
  `646ca42bb92fbcb70096b4f17bc6554852604830`
- Qualified D02 final PR head `646ca42b...` has the same tree as BASE.
- PR #149: `MERGED`; merge commit `8d8e3955...`; hosted F4 run `47489631833`
  at head `646ca42b...` completed `success`.
- `origin/main` at preflight equalled BASE (no divergent local commits).
- No pre-existing D03 branch or remote branch existed; one branch was created
  from the exact BASE with `git switch -c`.
- The only pre-existing foreign untracked path was
  `docs/pr-artifacts/perf-06-b/evidence/f2-ci-status.txt` with the expected
  SHA-256 `c286db99...e7c7`; it was left untouched and never staged.

## Toolchain and fixture

| Item | Value |
|---|---|
| Rust | `rustc 1.98.1 (48a229cea 2026-09-01)` |
| Cargo | `cargo 1.98.1 (797e8a9bc 2026-08-05)` |
| cargo-llvm-cov | `0.9.1` |
| Python | `3.12.3` |
| Protoc | pinned vendored `protoc-bin-vendored` 3.2.0, `libprotoc 31.1` |
| etcd fixture | official v3.6.17, archive size `25,282,039`, SHA-256 `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c` |
| `etcd --version` | `etcd Version: 3.6.17`, `Git SHA: 0689586` |
| Pinned crates | `etcd-client =0.20.0` (raw-channel), Tokio 1.53.3, Tonic 0.14.9, sha2 0.11.0 |
| Platform | Linux x86_64 |

`python3 tests/toolchain/check_policy.py` reported
`QUERVANT_TOOLCHAIN_POLICY_PASS version=1.98.1 manifests=16`.

## Frozen identities

| Identity | Value |
|---|---|
| `TESTED_D03` | `55808edf9a01c82eca9b7aafc7920f10ddd072f2` (tree `cc812f35ac7c782b9e219eb281d078e464a59a59`) |
| Approved plan copy | `docs/pr-artifacts/d03-coordinator-placement/DETAILED_PLAN.md`, normalized SHA-256 `65a8ff99bab335cc3911e961d5145d5eee8d1acdcbf35b724f2b8958ad78df90` (source SHA-256 `c88aa523f13aae20425cda560b66f5a37800585dd1d3ee23603f4dba930e93fc`) |
| Synthetic routing fixture | `5d5dc4e6c5908f65711420814eb95be27e3d9684`, parents `[BASE, TESTED_D03]`, tree `cc812f35...` |

## Protected-path check

The `BASE..TESTED_D03` delta contains only the allowlisted D03 paths. There is
no change to manifests/lockfiles, `rust-toolchain.toml`, `.github/`,
`quervant-core`, `quervant-objectstore`, D01 `rpc`/`proto`, D02 public catalog
types/codec/schema/selection, `tests/etcd/install-fixture.sh` or
`tests/etcd/protoc-path.py`. `git diff --check` is clean and the delta introduces
no `unsafe`, lint allowance or coverage exclusion.

## Plan copy normalization

The approved plan text was copied verbatim, then exactly one invisible trailing
space (line 323) was removed so the repository whitespace gate passes. No word,
requirement, ordering or decision changed. The source SHA-256 is
`c88aa523f13aae20425cda560b66f5a37800585dd1d3ee23603f4dba930e93fc`; the normalized
tracked copy SHA-256 is recorded above.

## Decisions during preflight

No HARD STOP condition occurred. The D02 source, toolchain, dependency pins and
pinned etcd fixture all matched the approved plan. The only ordinary AUTO-RESOLVE
adjustments were mechanical (see `decisions.md`).
