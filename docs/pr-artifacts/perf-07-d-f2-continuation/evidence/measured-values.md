# F2 continuation measured values

CONTINUE_TESTED `52256a96070d7d81563d3b2ad4875261d98db18c`.

- Q05 P: NoScores=42 (91 cancellation attempts), CountOnly=33 (73 attempts); total limit+cancel formula requests 184.
- D 16/16 serial/parallel; B/C 20/20 and 14/14.
- Physical 18/18; I01 47/73/15/stale1.
- RustFS 5/5; RF01 39/27/5/stale1/provider1→1,2→2,1→1; B1 1/1.
- QA01–QA18 PASS; probe-msrv PASS.
- Coverage default Lines 89,553/5,246/94.14%; all features 91,063/5,662/93.78%; branches unmeasured.
- Q06 cap: 30 position varints/bytes, zero cache/validated/insertion/admission/callback/key; phrase position counters >0 both passes.
- Q07 sibling: Lexical scalar bits 0x3fa414bcc0a3665d; Typed pages 11/10/9 then 8/7/6; select callbacks 12 and 4.
