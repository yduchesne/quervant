import json
from pathlib import Path
import subprocess
import sys

if len(sys.argv) < 5 or sys.argv[3] != "--":
    raise SystemExit("usage: capture_stdout_stderr.py OUT ERR -- COMMAND ...")
stdout_path = Path(sys.argv[1]).resolve()
stderr_path = Path(sys.argv[2]).resolve()
if stdout_path == stderr_path:
    raise SystemExit("stdout and stderr destinations must differ")
stdout_path.parent.mkdir(parents=True, exist_ok=True)
stderr_path.parent.mkdir(parents=True, exist_ok=True)
argv = sys.argv[4:]
with stdout_path.open("xb") as out, stderr_path.open("xb") as err:
    result = subprocess.run(argv, stdout=out, stderr=err, check=False)
print(json.dumps({"argv": argv, "returncode": result.returncode,
                  "stdout": str(stdout_path), "stderr": str(stderr_path)}))
raise SystemExit(result.returncode if result.returncode >= 0 else 128 - result.returncode)
