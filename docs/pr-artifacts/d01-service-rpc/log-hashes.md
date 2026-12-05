# D01 retained-evidence hashes

Raw logs, coverage JSON and child transcripts stay in the per-run external evidence
directory (outside the repository). This file records the SHA-256 of each retained file
so the receipts in `commands.md` are verifiable without committing raw artefacts.

`SHA256SUMS`-style list, generated with the vetted system `sha256sum`:

```text
95c914fc12f3e9e921cd0d658bee60f7d0c23ef96f683af95e67d56597b781ce  b02-check-policy.txt
b4edce0768d5e454df7c0deb12b25eb8039b7bfb5843747cd60d155d5d672596  b02-env.txt
4cd1d8788604320ed6258603478c72d498a255c7bfa9181202c1a4970834c4b5  b03-grep.txt
de568816b2eb9a1320ffcf99d1593b8d425722b18adbf9bfe65f2b0362c3154a  changed-files.txt
695bbecb60366907b880b0f71405e6e82c861c9db377b71af9cf4dc3217a4d54  core-all-before.txt
695bbecb60366907b880b0f71405e6e82c861c9db377b71af9cf4dc3217a4d54  core-all-after.txt
ee6f42cd71b350e39548843664488e89b9a3150107396c58d6f06364d0228c8d  core-default-before.txt
ee6f42cd71b350e39548843664488e89b9a3150107396c58d6f06364d0228c8d  core-default-after.txt
924cebf1a3b090fcd475a5a3cc351ce27a3aa96192d2063c2df6b42c87f9e3ea  dist-before.txt
1fe4ed05b25ebbbff1ce68781151d1dd727add350196b89f59c35ff3feb49602  dist-after.txt
d924e20c21102c9edb2d6283571930e929f582eaa1c51769c7d28389442334f2  dist-features.txt
635045e233d15e66a83f95b598a073a41352fa03314258568f6dbe710eb1df34  packages-before.txt
136e307e5d7198ef4c1cf0184ee6ef125a8777436fefb6312461cda4c942a090  metadata-before.json
d33c0c422e7c986c5241de021fc3cc53863395ff56b48be7793de4f9a72e2b28  metadata-resolve.json
a7a37d5d6d8f167a5529df5a5fba65563ad9fc0c17e6624d1c0bff7c37089391  metadata.json
293ff40c6cdfbc8408bedf9cb34131edc210d92ab2b051e601578de77c72baad  Cargo.lock.before
07eb4318150c64d0fc8791eda1037b7650797d35824f22e98cc7ecc2a9c15d5e  q01.txt
2706c26e7b6f901bb1b5c3c540c7d4f86d7fac69ac57bbf19487d39244e9cf15  q02.txt
87de988b36b3a4265faacb495b9b8583269c7e7880f702df31ba2e84d6480a0b  q03-start.txt
d921c2cef022907feeb8b346f2c49f1d1f9bad342fa5e31469bee1ebf2ba7a3c  q03.txt
91e1e7581d539c37312329d3fd783fa10f7072e8d79e21cd85c7cfce19d3321a  d01-coverage-summary.json
d5ff516f495a6e1d18b481efdc212a1fa53c6404bcf6428c1ada58b7751a5bd5  d01-coverage-lines.json
6cf91e46444f9d2903255775b667a34d0bae325e4063c532fc2aaee385bea003  d01-event.json
835e87300bc2fe8bb71da16f9d439e43672ccab263f584603414c82e4a61005f  d01-scope.out
```

Nothing in the evidence directory contains private keys or certificate material: the
PKI is generated inside each test's `tempfile::TempDir` and deleted with it. The child
stdout/stderr assertions in `n19` prove the harness does not leak it either.
```

Hosted CI job logs retained for this receipt (fetched with `gh run view --log`, so their
bytes are the GitHub CLI's rendering rather than the raw runner stream; run and job IDs
are the authoritative identity):

```text
run 47452153544  job 145456400661  scope
run 47452153544  job 145456484297  workspace
run 47452153544  job 145456484239  rustfs
run 47452153544  job 145456484337  benchmark-adapter-contract
run 47452153544  job 145456484403  python-benchmark-framework
run 47452153544  job 145463068465  rust (required aggregator)
```

The two retained CI logs in the external evidence directory have these SHA-256 values:

```text
80a309a18eba6da5b4525d0e98b1756023646f994d7c24dcb94b4726d7594f9b  ci-job-145456400661.log   (scope)
4e66df70aa61ddee1e8f636ad525e0aeb1153a0ac1135066eaf45448b46109d8  ci-job-145456484297.log   (workspace)
```
