"""Bind an inspected template to a set of local files, then validate the result."""

import argparse
import json
import os
import subprocess
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("source")
parser.add_argument("bindings", type=Path)
parser.add_argument("-o", "--output", required=True, type=Path)
parser.add_argument("--sha256")
parser.add_argument("--stagecut", default=os.environ.get("STAGECUT_BIN", "stagecut"))
args = parser.parse_args()
bindings = json.loads(args.bindings.read_text(encoding="utf-8-sig"))
if not isinstance(bindings, dict) or not all(isinstance(v, str) for v in bindings.values()):
    parser.error("Expected a JSON object mapping names to paths")
cmd = [args.stagecut, "template", args.source, "-o", args.output, "--json"]
if args.sha256:
    cmd.extend(["--sha256", args.sha256])
for key, path in bindings.items():
    cmd.extend(["--input", f"{key}={path}"])
subprocess.run(cmd, check=True)
subprocess.run([args.stagecut, "validate", args.output, "--json"], check=True)
