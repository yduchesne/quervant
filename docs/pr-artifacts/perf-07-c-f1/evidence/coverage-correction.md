# Coverage label correction

The original C report/PR/roadmap called 94.32% / 88.84% "lines / branches". The
raw llvm-cov table header at FIX_BASE is
`Filename Regions Missed Regions Cover Functions Missed Functions Executed Lines Missed Lines Cover Branches Missed Branches Cover`;
the correct historical interpretation is:

| Original source | Regions | Functions | Lines | Branches |
| --- | ---: | ---: | ---: | --- |
| TESTED_C QA11 default | 94.32% (142922; 8115 missed) | 88.84% (6665; 744 missed) | **94.01%** (85817; 5143 missed) | not measured (`0/0`, `-`) |
| TESTED_C QA12 all features | 94.03% (145680; 8690 missed) | 88.66% (6779; 769 missed) | **93.64%** (87327; 5558 missed) | not measured (`0/0`, `-`) |

Both line values pass the 85% gate. The original logs and report remain
byte-unchanged as historical evidence; this file corrects only their labels.

Final FIX_TESTED (`ee88fcb`) extraction via
`evidence/scripts/read_coverage_totals.py` on `f1-qa11.raw`/`f1-qa12.raw`:

| Final source | Regions | Functions | Lines | Branches |
| --- | ---: | ---: | ---: | --- |
| FIX_TESTED QA11 default | 94.33% (143034; 8115 missed) | 88.84% (6664; 744 missed) | **94.01%** (85876; 5143 missed) | not measured (`0/0`, `-`) |
| FIX_TESTED QA12 all features | 94.04% (145792; 8690 missed) | 88.65% (6778; 769 missed) | **93.64%** (87386; 5558 missed) | not measured (`0/0`, `-`) |
