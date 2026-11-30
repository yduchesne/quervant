import json
from pathlib import Path
import sys

expected_header = (
    "Filename Regions Missed Regions Cover Functions Missed Functions Executed "
    "Lines Missed Lines Cover Branches Missed Branches Cover"
)
results = []
for arg in sys.argv[1:]:
    path = Path(arg)
    rows = path.read_text(encoding="utf-8").splitlines()
    headers = [" ".join(row.split()) for row in rows if row.startswith("Filename")]
    totals = [row.split() for row in rows if row.startswith("TOTAL ")]
    if headers != [expected_header] or len(totals) != 1 or len(totals[0]) != 13:
        raise SystemExit(f"STOP: unexpected coverage table: {path}")
    row = totals[0]
    def metric(start):
        total, missed, reported = int(row[start]), int(row[start + 1]), row[start + 2]
        if total <= 0 or not 0 <= missed <= total or not reported.endswith("%"):
            raise SystemExit(f"STOP: invalid metric in {path}")
        percent = float(reported[:-1])
        if abs(percent - 100.0 * (total - missed) / total) > 0.0051:
            raise SystemExit(f"STOP: inconsistent metric in {path}")
        return {"total": total, "missed": missed, "percent": percent}
    regions, functions, lines = metric(1), metric(4), metric(7)
    if row[10:] != ["0", "0", "-"]:
        raise SystemExit(f"STOP: branch mode changed; request interpretation amendment: {path}")
    if lines["percent"] < 85.0:
        raise SystemExit(f"FAIL: line coverage below 85: {path}")
    results.append({"path": str(path), "regions": regions, "functions": functions,
                    "lines": lines, "branches": {"measured": False}})
if len(results) != 2:
    raise SystemExit("usage: read_coverage_totals.py DEFAULT_RAW ALL_FEATURES_RAW")
print(json.dumps(results, indent=2))
