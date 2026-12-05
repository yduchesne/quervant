# D01-F2 test traceability

| Invariant | Finding | Case | Test symbol | Topology | Status | Observed assertion |
|---|---|---|---|---|---|---|
| F2-I01 | F1-R01 | F2-S01 | `rpc::server::tests::f2_s01_counts_each_returned_sample_before_end` | unit mapper | PASS | (0,0) -> (1,3) -> (2,8); End claims 2/8 and does not overwrite |
| F2-I01 | F1-R01 | F2-S02 | `rpc::server::tests::f2_s02_partial_error_preserves_actual_prefix_totals` | unit mapper | PASS | prefix (2,8) preserved across typed Cancelled with exact id; source dropped once; fused |
| F2-I01/I03 | F1-R01 | F2-S03 | `rpc::server::tests::f2_s03_outer_drop_releases_source_with_partial_counts` | unit mapper | PASS | (1,3) after two yielded items; witness 0 before drop, 1 after outer drop |
| F2-I01 | F1-R01 | F2-S04 | `rpc::server::tests::f2_s04_end_is_not_an_accounting_source` | unit mapper | PASS | isolated End claims 99; pair stays (1,3); End returned unmodified |
| F2-I01 | F1-R01 | F2-S05 | `rpc::server::tests::f2_s05_no_samples_means_zero_measured_payload` | unit mapper | PASS | three zero-sample subcases (empty source, error after Start, outer drop after Start) stay (0,0); witness 1 |
| F2-I02 | F1-R01 | F2-S06 | `rpc::server::tests::f2_s06_oversized_sample_is_not_counted` | unit mapper | PASS | fixture encoded_len > 16384; fixed Internal with exact id; pair stays (1,3); witness 1; fused |
| F2-I02 | F1-R01 | F2-S07 | `rpc::server::tests::f2_s07_counter_overflow_is_atomic_and_terminal` | unit mapper | PASS | samples=u32::MAX/payload=7 and payload=u64::MAX-2 subcases: pair unchanged, Internal, witness 1, fused |
| F2-I04 | F1-R02 | F2-C01 | `rpc::client::tests::f2_c01_impossible_terminal_advance_is_never_success` | unit reader | PASS | Complete and Failed: public reads fused Ok(None) with zero source polls; direct advance -> ProtocolViolation(Transcript), state unchanged, frame polled |
| F2-I06 | F1-R04 | F2-N01 | `f1_n01_stalled_flow_control_shutdown_is_bounded_and_typed` | real child process | PASS | saved spawned pid (non-zero, different from parent) equals reaped receipt pid; stall barrier, typed receipt and resumed-stream failure retained |
| F2-I05 | F1-R03 | F2-L01a | `f1_n05_production_trace_events_are_exact_and_secret_free` | real child process + collector | PASS | positive first partial sample (seq 1, [1,1]) read from the real server before cancellation |
| F2-I05 | F1-R03 | F2-L01b | `f1_n05_production_trace_events_are_exact_and_secret_free` | real child process + collector | PASS | quiescent receiver delta in 1..64; trace samples == delta; payload == 2*samples in 2..128; outcome dropped/error, never eof; role=1, method=ProbeTransport |
| F2-I05 | F1-R03 | F2-L01c | `f1_n05_production_trace_events_are_exact_and_secret_free` | real child process + collector | PASS | completed probe retains samples=2/payload=6/outcome=eof with verified role and method; exactly two events per known request id |
| F2-I05 | F1-R03 | F2-L01d | `f1_n05_production_trace_events_are_exact_and_secret_free` | real child process + collector | PASS | each captured event's field multiset equals the prescribed literal set (no duplicates, no extras, no missing) |
| F2-I05 | F1-R03 | F2-L02 | `f1_n05_production_trace_events_are_exact_and_secret_free` | real child process | PASS | generated client and server certificate and private-key bodies (per-line >=32 chars and contiguous concatenation) absent; marker/fingerprints/principal absent; no overflow |
| F2-I07 | regression | RG01 | `entire affected-package coverage execution` | local package + real children | PASS | 133 library + 17 contract + 32 real-process executed, 1 ignored child entry; existing N01-N19 and F1-C cases all pass; coverage 95.8478% |

All rows executed at source `741da1151ced6190dbf49176ea1bf399abdd64ac` with Rust 1.98.1.

## Superseded F1 assertions (not rewritten)

The F1 report claimed F1-L03/L04 and F1-N01 as accepted. Those rows were insufficient:

- F1-L03 interrupted the probe after `Start` only, so the zero-byte accounting defect was
  invisible, and it did not assert the partial aggregate, the independent receiver delta,
  the verified terminal role/method or an exact field multiset. Superseded by F2-L01a-d.
- F1-L04 checked one certificate body line and no private-key body. Superseded by F2-L02.
- F1-N01 compared `receipt.pid` with itself. Superseded by F2-N01.

The historical F1 artifacts remain unchanged as a record of what was actually executed.
