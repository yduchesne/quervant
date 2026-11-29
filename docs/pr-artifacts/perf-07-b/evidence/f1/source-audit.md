# PERF-07-B-F1 source audit

FIX_BASE `5a2b79219e441bf7eadb2362601befcc0ea3956b` (tree `c5f3cfd7ebcc1222266a6a51267b50f1ccaa8906`)
FIX_TESTED `05d6cc78ffb0b5b03a0c1c6c2305ec3cb4c06fd5` (tree `e9f59d0e3540209e81da9549edb9f2ee1eedff0d`)

## Changed files

M	crates/quervant-core/src/search/unified.rs
M	crates/quervant-core/src/segment/postings.rs
M	crates/quervant-core/src/segment/reader.rs
M	crates/quervant-core/tests/pr15g_b_rustfs.rs

## Blob identities (FIX_BASE -> FIX_TESTED)

| path | before | after |
| --- | --- | --- |
| `crates/quervant-core/src/segment/reader.rs` | `abf4f520760c218de243058ea9583ea8b6183ff9` | `ebcc66595c26a2286cec332fb04dec2b71ca4f1a` |
| `crates/quervant-core/src/search/unified.rs` | `8aea459f7d0f0410fc53693092c64708acf1a3f2` | `d308b98e532199d2155bfd56b1bea38575c29f17` |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | `0aca8ccad19d9797a48d6572008d00b320cf6f29` | `409299fc000713c4f953d45669b4e9f885394cb5` |
| `crates/quervant-core/src/segment/postings.rs` | `f4d3a72163fbf26c15d8edc865d957faa2d220d6` | `bd35c75a2e20821cb46a7070a9c0475f64457719` |

The applied diff was verified byte-identical to the supplied canonical patch
(SHA-256 `fc8ff19805c79dba2f0c848f93372673b4c03aa8d16ac7df1c026623983d5eb2`) via `cmp`.

## Scope

- Rust delta: exactly the four paths above, each limited to the regions in plan §3.1.
- Production behaviour: unchanged. Only test bodies (R12, Q04), RF01 assertions and three
  API comment blocks changed.
- All other tracked paths equal FIX_BASE:

```
changed: crates/quervant-core/src/search/unified.rs
changed: crates/quervant-core/src/segment/postings.rs
changed: crates/quervant-core/src/segment/reader.rs
changed: crates/quervant-core/tests/pr15g_b_rustfs.rs
```

## Test registrations

- lib: 1254 names, identical set to the FIX_BASE baseline (20 `perf07b_`).
- `perf06_c2_physical`: 16 names, identical set.
- `pr15g_b_rustfs`: 3 names, identical set (all ignored by attribute).
- `segment::tests::` exact prefix: 83 names; the broad substring filter selects 85
  (two `storage::segment::tests::` collisions), all passing.
