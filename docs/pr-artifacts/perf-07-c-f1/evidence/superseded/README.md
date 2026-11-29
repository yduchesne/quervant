# Superseded receipts

These receipts were recorded against the first frozen F1 commit `a5004b7` and
are preserved only to disclose the failed/superseded attempt. `f1-qa04` failed
with `explicit_counter_loop` in the s3-gated RF01 walker. The mechanical fix
(`for (rank, hit) in (start..).zip(...)`) changed only loop mechanics; FIX_TESTED
was re-frozen as `ee88fcb`, moved to evidence directory `verEFF0Z`, and every
final acceptance command was rerun. These files are not final acceptance evidence.
