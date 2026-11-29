# PERF-07-C-F1 measured values (final FIX_TESTED `ee88fcb`)

Source-linked receipts: `evidence/commands/f1-r04.raw`, `f1-r05.raw`, `f1-r09.raw`.

## R04 — retained metadata (six records)

Setup (one roomy P/M1 preparation):

| Field | Value |
| --- | ---: |
| owner_bytes (M) | 3539 |
| physical_capacity_slots | 9 |
| effective_capacity_slots | 9 |
| physical_payload_bytes (P) | 9 |
| effective_payload_bytes (E) | 9 |
| used_after_prepare_bytes | 3557 |

Row records (all: 3 preparations each):

| Row | limit | owner | residual | pressure | used after first | used after repeat | used after pressure release | expected retained payload | used after drop |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| B0 | 0 | — | — | — | 0 (before drop) | — | — | — | 0 |
| B1 | 4194304 | 3539 | 8 | 4190757 | 4194296 | 4194296 | 3539 | 0 | 0 |
| B2 | 4194304 | 3539 | 9 | 4190756 | 4194304 | 4194304 | 3548 | 9 | 0 |
| B3 | 4194304 | 3539 | 17 | 4190748 | 4194296 | 4194296 | 3548 | 9 | 0 |
| B4 | 4194304 | 3539 | 18 | 4190747 | 4194304 | 4194304 | 3557 | 18 | 0 |

`used_after_first/repeat` include the deliberately held pressure reservation;
`used_after_pressure_release` excludes it. `expected_retained_payload_bytes` is an
oracle, not a measured charge.

## R05 — encoded-reader admission (one record)

| Field | Value |
| --- | ---: |
| encoded_reader_bytes | 2073 |
| reader_limit_bytes | 4145 = 2*2073 - 1 |
| refused_requested_reader_bytes | 4146 = 2*2073 |
| reader_used_with_first_guard_bytes | 2073 |

This is the active-reader encoded-byte account, distinct from C's effective
payload account.

## R09 — actual-capacity finalizer rows (two records)

| Row | requested slots | actual slots | actual bytes | allowance | budget limit | before finalize | after finalize | after release |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| topup | 16 | 16 | 16 | 9 | 16 | 9 | 16 | 0 |
| refuse | 16 | 16 | 16 | 9 | 15 | 9 | 0 | 0 |

Both rows used independently allocated vectors; in this run both reported actual
capacity 16 (host observation, not a portable constant).
