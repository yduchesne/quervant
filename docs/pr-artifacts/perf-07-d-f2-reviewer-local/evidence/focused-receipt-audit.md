# Focused receipt and archive audit

TESTED `5624c039df0181f748652f3f6acf9ecd6064f4ee` tree `a07f06cda385ee9510843e20725f852c9aea7047`.

All seven focused command/decoded-output/identity checks passed; existing QA01–QA18 were reused without re-execution.

| Label | Disposition | Decoded raw bytes | Decoded SHA-256 |
|---|---|---:|---|
| `d-serial` | PASS | 2386 | `9f41f9efd5c8d77ae61999ead12c679829df3890dc0ed14d544c4e1d7018f391` |
| `d-parallel` | PASS | 2111 | `9de0db3025cd51ea75f3ec7c4ba005d1f09152020047ed27b4f0abc4b54e6f19` |
| `b-regression` | PASS | 2054 | `c81389177e89f94bc955c71dac6aae530e10710d5e89df11989e64eb6c456b7f` |
| `c-regression` | PASS | 1584 | `928391c1e75dc8b01db21f4eeafa01803df7e838581a0361770f4866caa2819a` |
| `physical` | PASS | 3260 | `34c1866252c945d24130296ab060e212419ee73cfb655fc04912d84d9bb09b6f` |
| `rustfs-d` | PASS | 1354 | `f5b8cc4792e32d4dc0b6d943374b84d196ebd136fb8bebeda7e74e9b6173f078` |
| `rustfs-regression` | PASS | 345 | `a32b0835188fa1a45d9efd187bdd807779e8a45cd763223cbcdb52da4ceea7f3` |

The separate `evidence-provenance.md` identifies which rows were recovered versus narrowly rerun.

