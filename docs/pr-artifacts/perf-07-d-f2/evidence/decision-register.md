# F2 decision register

| ID | Trigger | Action |
|---|---|---|
| D10 | Q03 wrong unused literal entries | Corrected exactly to z/z and asserted. |
| D07 | X01 late locals shadowed three-live controls | Renamed late locals to corrupt_*; later rows retain three-live. |
| D08 | Q06 cap used pristine certified owner | Fresh corrupted-P owner per mode; cap30 reads now proven. |
| D09 | B02 had 12 calls with redundant query | Saved call1 token; removed redundant query; call11 uses same-demand old token. |
| D31 | Remaining known rows authorized | Not completed in this execution; status remains BLOCKED rather than claiming closure. |
