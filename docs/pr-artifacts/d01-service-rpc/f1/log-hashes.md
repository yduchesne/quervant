# D01-F1 retained-evidence hashes

Raw logs, coverage JSON and child trace output stay in the per-run external evidence
directory. This list records the SHA-256 of each retained receipt (generated with the
vetted system `sha256sum`), so `commands.md` is verifiable without committing raw
artefacts. No key material, certificate bytes, profile files or raw traces are
committed to the repository.

Additional hosted receipts (fetched with `gh run view --log`, so their bytes are the
GitHub CLI rendering rather than the raw runner stream; run/job IDs are authoritative):

```text
21a47da2a3bd14e0a6f31e226e40d88aaf8a49f3179bd9711ba48527be1d3f7c  ci-f1-scope.log        (run 47466135648 job 145503287977)
f958f799f6c338a44ccc5532fca7ec3f24db3088ced21edc32bd7033c88c8d8c  ci-f1-workspace.log    (run 47466135648 job 145508965732)
9ced0049afd1f65d3473fd0ea159ea50d8a2f7348992226909ffee12993a7128  ci-adapter-fail-run1.log (attempt 1 external 429)
```

Local receipts:

```text
a82d362184cea53acd9178f710f0068cd93da7b80a34a126cea77d86f93991e1  p0-env.txt
9fa83548e6559e2a195c5154f7f519932a6856ce98be2f86e10f38947170bd25  p0-tokio-timeout.txt
8dca5ec89d9e0c5273d84b36151a68253ba34b8a955df6f799fdeadb8a07411f  p0-tonic-acceptor-new.txt
6ac0b4276d29df6459f067a8c09c6683541d7af3e1007b6c765c1b88812dd2e1  p0-tonic-acceptor.txt
23fae33db24953b98527da8546c674c23639856eb16de932f9a9841756ec120d  p0-tonic-serve-drain.txt
a645f575e42450d2653f50e016365ca04f847082e171fcbe2f0803380c980629  p0-tonic-serve.txt
b9d261487437aebf0b723ad79908a5b8c7aa23c1dc426dc02b4d389df206f161  p0-tonic-streaming.txt
0b41f5906c3b8c4c20a36e5fa70645eeff3321607ef33eec080f047fa6919fa7  p0-tonic-tls.txt
5a6d2a34d066c16d9147d07205878e6f22c5d947d9c976c11a28dc8b1bb5a4f8  p0-tracing-api.txt
d4d7fe582c22f39f3aa8ed913f4bc7b0c3b653d7362acc3b86c73afeff6bbdb5  p0-tracing-api2.txt
7e1b3fce653e363fa8483309f6c9bfdfebc74c1d9113b3a8202d07583fe867a8  p0-tracing-api3.txt
71a93686897ec96025a7e8eb493b464d3fcec789617934fef66d6aa05a33e676  qf01.txt
3dbb68b2ed7021cc83c4be276ab2df197ab5802c28ddca60e1fb2ebcee5a0b64  qf02.txt
364a841e434005239732e43b97c39c5a88cde00e9a7266e55b0827f0484c4db9  qf03.txt
60cf0f03f841baae8be7b4103af762137c4c0461fee8e04d8d0cb131dc0ff789  f1-coverage-lines.json
b15947282f5b52d0557bc689e7517c5db748a6a6cdfa5e72ed3ab06443ca3672  f1-coverage-summary.json
3811e1208ddd6af176699b46e1a75bc12976a72a1308456f518764ec2e1009bc  f1-event.json
a7a37d5d6d8f167a5529df5a5fba65563ad9fc0c17e6624d1c0bff7c37089391  f1-metadata.json
fd63e2814f7f4e227ccdb126c660f2bdbccdc30fcb5d18656e4650e3de172a4e  f1-scope.out
695bbecb60366907b880b0f71405e6e82c861c9db377b71af9cf4dc3217a4d54  start-core-all.txt
ee6f42cd71b350e39548843664488e89b9a3150107396c58d6f06364d0228c8d  start-core-default.txt
d924e20c21102c9edb2d6283571930e929f582eaa1c51769c7d28389442334f2  start-dist-features.txt
```
