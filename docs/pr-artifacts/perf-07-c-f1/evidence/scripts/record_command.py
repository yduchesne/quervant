#!/usr/bin/env python3
"""Record a command against a clean immutable Git revision; no shell."""
import argparse
import datetime as dt
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path


def utc():
    return dt.datetime.now(dt.timezone.utc).isoformat()


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args])


def snapshot(root):
    tracked = git(root, "status", "--porcelain=v1", "--untracked-files=no").decode()
    untracked = [p.decode("utf-8") for p in git(root, "ls-files", "--others", "--exclude-standard", "-z").split(b"\0") if p]
    return {
        "head": git(root, "rev-parse", "HEAD").decode().strip(),
        "tree": git(root, "rev-parse", "HEAD^{tree}").decode().strip(),
        "tracked_status": tracked,
        "untracked_paths": sorted(untracked),
        "unexpected_untracked": sorted(p for p in untracked if not p.startswith("docs/")),
    }


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("argv", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.argv[1:] if args.argv[:1] == ["--"] else args.argv
    if not command or not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,79}", args.label):
        raise SystemExit("command and a safe unique label are required")
    root, out = Path(args.root).resolve(), Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    raw, meta = out / (args.label + ".raw"), out / (args.label + ".json")
    if raw.exists() or meta.exists():
        raise SystemExit("refusing to overwrite an existing receipt")
    before = snapshot(root)
    record = {
        "label": args.label, "argv": command, "cwd": str(root),
        "started_utc": utc(), "before": before,
        "recorder_sha256": digest(Path(__file__).resolve()),
        "command_executed": False, "command_returncode": None,
        "wrapper_exit": 125,
    }
    blocked = bool(before["tracked_status"] or before["unexpected_untracked"])
    error = None
    with raw.open("xb") as output:
        if blocked:
            error = "source is dirty or unexpected untracked input exists"
            output.write((error + "\n").encode())
        else:
            process = None
            try:
                env = dict(os.environ)
                env["CARGO_TERM_COLOR"] = "never"
                process = subprocess.Popen(command, cwd=root, env=env,
                                           stdout=output, stderr=subprocess.STDOUT)
                record["command_executed"] = True
                record["command_returncode"] = process.wait()
            except KeyboardInterrupt:
                error = "recorder interrupted; command is not accepted"
                if process is not None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
                    record["command_returncode"] = process.returncode
            except OSError as exc:
                error = f"launch failed: {exc}"
                output.write((error + "\n").encode())
    try:
        after = snapshot(root)
        identity_ok = (before["head"] == after["head"] and
                       before["tree"] == after["tree"] and
                       not after["tracked_status"] and
                       not after["unexpected_untracked"])
    except (OSError, subprocess.CalledProcessError) as exc:
        after, identity_ok = {"snapshot_error": str(exc)}, False
    code = record["command_returncode"]
    if error is None and identity_ok and code is not None:
        record["wrapper_exit"] = code if code >= 0 else 128 - code
    record.update({
        "finished_utc": utc(), "after": after,
        "immutable_source_verified": identity_ok and not blocked,
        "error": error,
        "raw_file": raw.name, "raw_bytes": raw.stat().st_size,
        "raw_sha256": digest(raw),
    })
    with meta.open("x", encoding="utf-8") as f:
        json.dump(record, f, indent=2, sort_keys=True)
        f.write("\n")
    print(json.dumps({"receipt": str(meta), "raw": str(raw),
                      "command_returncode": code,
                      "wrapper_exit": record["wrapper_exit"],
                      "immutable_source_verified": record["immutable_source_verified"]}))
    return record["wrapper_exit"]


if __name__ == "__main__":
    sys.exit(main())
