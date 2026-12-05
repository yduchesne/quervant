# D02 input and evidence hashes

- Supplied plan (authoring input), original bytes:
  `sha256 = ee23c0131486781247f4a7241dfdf9470e42dea25ef554120ae7f35d396a9be8`
- `DETAILED_PLAN.md` copy, normalized only by stripping Markdown hard-break trailing
  whitespace (no content change), as permitted by §12.2:
  `sha256 = 812cd74df91717400d497fab84286ecdf6de8fc4cac7567448b457365db9a792`
- `BASE = 1a9a3002ca9ee31bc34f386bad3137b7d4d5366d`
- `TESTED_D02 = 56e9492205b0e634c3e87057e7d20f46e25cb797`
- `TESTED_TREE = 3eaffdaf44c15385389def07a0f79ce05164d04a`
- Pinned etcd archive SHA-256: `5c6365e03d0c81f605458f3f9a115f6daaebca08d1fb42d3ab0f1a38fd30909c`
- Vendored `protoc`: `libprotoc 31.1` (crate `protoc-bin-vendored-linux-x86_64` 3.2.0)

Raw command logs, coverage JSON and fixture binaries are kept outside the repository
(owned temporary directories); no secrets, PEM/DER, data directories or build artifacts
are committed.
