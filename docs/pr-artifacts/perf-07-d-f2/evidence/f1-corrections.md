# PERF-07-D-F2 F1 corrections

| Historical statement | Correction |
|---|---|
| Q02 forced C `(12,0,0)` | Native all-true mask yields `(12,12,0)`; warm `(0,0,0)`. This F1 plan oracle was wrong; F2 preserves actual C behavior. |
| Q06 cap zero positional reads | F1 measured the pristine certified owner. F2 binds fresh corrupted-P owners; cap5 reads 30 positional varints/bytes. |
| F1 Q06 had 38 searches | F2_BASE has 40; F2 corrects cap owner and paired recoveries. |
| F1 B02 had 11 calls | F2_BASE had 12; F2 saves call-1 NoScores token and removes the redundant query. |
| Q01 work/repeat closure | F2 preserves 100 calls but work/repeat/cursor-tuple closure remains incomplete. |
| Q05/B01 measurements | F1 logs did not print actual P/F/R; F2 retains only the measurements it actually prints. |
| Q06 phrase positional work | F2 still does not capture positive phrase position counters. |
| I01/RF01 strengthened | I01 has full fields/tuples; RF01 file is unchanged from F2_BASE. |
| F1 incomplete list | X01 mask shadow, Q02 B1 and Q07 sibling/normless rows were also incomplete. |
| Coverage parser provenance | F1 parser receipt absent; F2 does not fabricate one. |
| Old QA18 blocked line | Historical; canonical lock is repaired and F2 QA18/probe-msrv pass. |
