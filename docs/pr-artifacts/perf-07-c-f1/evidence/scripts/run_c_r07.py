#!/usr/bin/env python3
import argparse, json, shutil, subprocess
from pathlib import Path
TEST = "index::snapshot::verified_state_cache::perf07c_r07_concurrent_first_preparation"
p = argparse.ArgumentParser(); p.add_argument("--build-json", type=Path, required=True); p.add_argument("--log", type=Path, required=True)
a = p.parse_args(); t = shutil.which("timeout")
assert t, "BLOCKED: no timeout"
exes = set()
for line in a.build_json.read_text().splitlines():
    i = json.loads(line)
    if (i.get("reason") == "compiler-artifact" and i.get("target", {}).get("name") == "quervant_core"
            and i.get("target", {}).get("kind") == ["lib"] and i.get("profile", {}).get("test") is True
            and i.get("executable")):
        exes.add(i["executable"])
assert len(exes) == 1, exes
argv = [t, "--signal=TERM", "--kill-after=5s", "30s", exes.pop(), TEST, "--exact", "--nocapture", "--test-threads=1"]
with a.log.open("xb") as out:
    r = subprocess.run(argv, stdout=out, stderr=subprocess.STDOUT, check=False)
raw = a.log.read_text(errors="replace")
receipt = {"argv": argv, "returncode": r.returncode, "one_test_selected": "running 1 test" in raw, "one_passed": "test result: ok. 1 passed; 0 failed;" in raw}
print(json.dumps(receipt, indent=2))
assert r.returncode == 0 and receipt["one_test_selected"] and receipt["one_passed"], "STOP: R07 isolated run not green"
