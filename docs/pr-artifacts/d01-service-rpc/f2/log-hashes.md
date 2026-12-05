# D01-F2 retained-evidence hashes

Raw logs, coverage JSON and the working pre-implementation inventory stay in the per-run
external evidence directory (outside the repository). The SHA-256 values below were
produced with the vetted system `sha256sum`. No key material, certificate body, profile,
raw trace, generated Rust or binary artefact is committed.

```text
a82d362184cea53acd9178f710f0068cd93da7b80a34a126cea77d86f93991e1  p0-env.txt
ee6f42cd71b350e39548843664488e89b9a3150107396c58d6f06364d0228c8d  p0-core-default.txt / f2-core-default.txt (identical)
695bbecb60366907b880b0f71405e6e82c861c9db377b71af9cf4dc3217a4d54  p0-core-all.txt / f2-core-all.txt (identical)
1fe4ed05b25ebbbff1ce68781151d1dd727add350196b89f59c35ff3feb49602  p0-distributed.txt / f2-distributed.txt (identical)
d924e20c21102c9edb2d6283571930e929f582eaa1c51769c7d28389442334f2  p0-distributed-features.txt / f2-distributed-features.txt (identical)
aa83afa5dd49d2b5c5191e767bffa9d0c75ea443cb85d8a595878e6647155018  f2-expected-red.txt
fadc7b4bc66400c2b1ca6c2f634d60066a6a54209465607c73377de046df91d7  f2-focused.txt
c7595fa1779cbe4dfba011bb0c58cf68333b496755761843237d479c56e0a2be  f2-focused-corrected.txt
cf1816db935e33a151b292720a44373fc22de924ab3bbc1ab815910219955cf7  q2-01.txt
8d6b35b83b6930bb98f801852412aae93bad3f7ef37f6391d3d27165253f4008  q2-02.txt
dfab85db1ebaa8e8c2f17eb339683ecbb32acc1065d016bc9f39ee4206bcdddd  q2-03.txt
1acb665ee88eedbf3b4bbbb213c62b3394e70b85af98992421ebebb572d47137  q2-03-attempt1-truncated-log.txt
04085b21bb01754768d01be40e8c87e9ed2b975b7f7993073de225e7c8579532  f2-coverage-summary.json
f04c01eea225cf349f10c9e063927da4f33bdda6bcc5596030379b6aae2ef74d  f2-coverage-lines.json
68a98eef124cbe229de81dcdd6333250c986f069a3f7ebcfb326e420567f2ddf  f2-event.json
fd63e2814f7f4e227ccdb126c660f2bdbccdc30fcb5d18656e4650e3de172a4e  f2-scope.out
a7a37d5d6d8f167a5529df5a5fba65563ad9fc0c17e6624d1c0bff7c37089391  f2-metadata.json
d036ff4a2059e991ca1c28b311ba0939bdcd97d4195b0b1d92fca2708cd23333  f2-pre-implementation.md
65e87b9ebc3d47c7af0be078c431f8bd37c8ae12a28f23bd7016d74ace05ce18  ci-f2-scope.log      (run 47469221263 job 145513461539)
8b4abf6992730a0084f290df065a967857f8d31ccef15824c2ad4b0135e215ca  ci-f2-workspace.log  (run 47469221263 job 145513525958)
```

Hosted job logs were fetched with `gh run view --log`, so their bytes are the GitHub CLI
rendering; the run/job IDs are the authoritative identity.

Plan SHA-256 (supplied == committed copy):
`afd221b4cf3768a70ba892f4f255971353ebe92507e3af1275088b61e05c83e0`.
