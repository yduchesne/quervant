# D02 catalog contract (implemented)

- Namespace `/quervant/v1/`; catalog prefix `/quervant/v1/catalog/`.
- Keys: `meta`, `indexes/<16hex>`, `names/<name>`, `schemas/<16hex>/<16hex>`, `ops/<32hex>`.
- Envelope: `QCAT` + u16 BE version(1) + kind + reserved(0) + u32 BE body length + body
  + SHA-256 trailer over `b"quervant-catalog-record-v1\0" || frame`.
- All catalog integers big-endian; core descriptor opaque little-endian core bytes.
- Kinds: 1 Meta, 2 Index, 3 Name, 4 Schema, 5 Receipt.
- Command digest: `b"quervant-catalog-command-v1\0" || cid16 || op16 || tag || body`.
- Routing v1: SHA-256 key bytes, first 8 BE, modulo fixed count (1..=1024).
- Lifecycle tags: Creating=1, DeletingUnprovisioned=2, Deleted=3.
- Mutation: one etcd Txn against exact meta bytes/revision + observed mod-revisions +
  version-zero preconditions for new keys; empty failure branch; immutable receipt.
- Verified literal vectors (create): meta `51434154…`, index `…5d`, name `…1e`,
  schema `…59`, receipt `…80`, create digest `ea7fb084…228494cc`, rename digest
  `93d1c433…6626c842` (all reproduced byte-exact by the Rust codec tests).
