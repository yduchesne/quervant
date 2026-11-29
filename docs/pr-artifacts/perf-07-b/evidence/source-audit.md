# PERF-07-B source audit

BASE_B `8a89fc6d1bca88941967ddc9b29d686b64a0a97a` (tree `20bb3f91f21ebde47a84378530f60db3eaecafee`)
TESTED `25649c49b7be45cf47129230d1396409fa7ecd00` (tree `f61d372801af995d304ae9faf54779f37877c09f`)
RED `5a625c8ae23b903921999198d6942d48a5e152c8`

## Changed files BASE_B..TESTED

| path | BASE_B blob | TESTED blob |
| --- | --- | --- |
| `crates/quervant-core/src/search/execute.rs` | `dbc863219716475db21cbb9739bf52557c2e61c3` | `dabece3414ebb0f92c68ff6564ec0cbc26faefcb` |
| `crates/quervant-core/src/search/unified.rs` | `b60322503baa099ef333c9221a9577cd779f6322` | `8aea459f7d0f0410fc53693092c64708acf1a3f2` |
| `crates/quervant-core/src/segment/postings.rs` | `4a3abeeb921cb5ca8ecbbd93a2b71c49c4f3f538` | `f4d3a72163fbf26c15d8edc865d957faa2d220d6` |
| `crates/quervant-core/src/segment/reader.rs` | `fd5a44281dc17e013760af7d702d31529a15616f` | `abf4f520760c218de243058ea9583ea8b6183ff9` |
| `crates/quervant-core/tests/perf06_c2_physical.rs` | `1b51044349e0457cdd55b68c3f15172c2ea1bada` | `50158feb588bb0bf16c1d4eb717e28489c29e371` |
| `crates/quervant-core/tests/pr15g_b_rustfs.rs` | `073cd94aa6cd39c10d9960ba79f04fb88aa5d427` | `0aca8ccad19d9797a48d6572008d00b320cf6f29` |

## Protected-path verification

All other tracked paths are byte-identical between BASE_B and TESTED:

```
changed: crates/quervant-core/src/search/execute.rs
changed: crates/quervant-core/src/search/unified.rs
changed: crates/quervant-core/src/segment/postings.rs
changed: crates/quervant-core/src/segment/reader.rs
changed: crates/quervant-core/tests/perf06_c2_physical.rs
changed: crates/quervant-core/tests/pr15g_b_rustfs.rs
```

Authoritative anchors unchanged at BASE_B (Appendix A): all 23 matched.

## Production diff review (two authorized production files)

- `segment/postings.rs`: private key/binding/cache/state types, three constructor field initializers, `with_validation_cache`, `is_certified_eligible`, `certified_detail_eligible`, `publish_completed_validation_if_bound`, the `read_one_with` clean-history wrapper with the shared body renamed to `read_one_body_with`, `read_doc_id(detail)`, `finish(detail)`, the three conditional omissions, the frozen `detail` field on `DocFreqPostingsReader`, and `cfg(test)` observation/fault support. No encoder, validator or public signature changed.
- `segment/reader.rs`: one owner field, its `Empty` initializer, the checked binding at the tail of `postings_for_entry`, and the appended `perf07b_tests` module.

## Test-only additions

- `search/execute.rs`, `search/unified.rs`, `tests/perf06_c2_physical.rs`, `tests/pr15g_b_rustfs.rs`: exactly one `PERF07B_TESTS_BEGIN..END` block each; the original bytes are intact outside it (Appendix C PASS).

## Appendix C

```json
{
  "base": "8a89fc6d1bca88941967ddc9b29d686b64a0a97a",
  "checked_files": [
    "crates/quervant-core/src/search/execute.rs",
    "crates/quervant-core/src/search/unified.rs",
    "crates/quervant-core/tests/perf06_c2_physical.rs",
    "crates/quervant-core/tests/pr15g_b_rustfs.rs",
    "crates/quervant-core/src/segment/reader.rs",
    "crates/quervant-core/src/segment/postings.rs"
  ],
  "failures": [],
  "r01_body_sha256": {
    "25649c49b7be45cf47129230d1396409fa7ecd00": "64aa93f8dfbf813d53caa5726e8b811e433ea769df429193cd5856452e93f5ea",
    "5a625c8ae23b903921999198d6942d48a5e152c8": "64aa93f8dfbf813d53caa5726e8b811e433ea769df429193cd5856452e93f5ea"
  },
  "red": "5a625c8ae23b903921999198d6942d48a5e152c8",
  "status": "PASS",
  "tested": "25649c49b7be45cf47129230d1396409fa7ecd00"
}
```
