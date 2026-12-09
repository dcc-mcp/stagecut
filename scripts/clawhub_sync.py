"""Validate and publish StageCut skills to ClawHub (https://clawhub.ai/)."""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / ".github" / "clawhub-skills.json"
DEFAULT_CLI = os.environ.get("CLAWHUB_CLI_PACKAGE", "clawhub@0.24.1")


def npx_cmd(cli: str, *args: str) -> list[str]:
    npx = shutil.which("npx.cmd" if os.name == "nt" else "npx") or "npx"
    return [npx, "--yes", cli, "--no-input", *args]


def main() -> int:
    parser = argparse.ArgumentParser(description="Dry-run or publish StageCut skills to ClawHub")
    parser.add_argument("--manifest", type=Path, default=MANIFEST)
    parser.add_argument("--cli", default=DEFAULT_CLI)
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--changelog", default="Release StageCut skills")
    args = parser.parse_args()

    entries = json.loads(args.manifest.read_text(encoding="utf-8"))["skills"]
    for entry in entries:
        skill_dir = ROOT / entry["path"]
        slug = entry["slug"]
        version = entry["version"]
        if not (skill_dir / "SKILL.md").is_file():
            raise SystemExit(f"Missing SKILL.md at {skill_dir}")
        cmd = npx_cmd(
            args.cli,
            "publish",
            str(skill_dir),
            "--slug",
            slug,
            "--version",
            version,
            "--changelog",
            args.changelog,
        )
        if args.dry_run:
            print("DRY-RUN:", " ".join(cmd))
            continue
        print("RUN:", " ".join(cmd), flush=True)
        proc = subprocess.run(cmd, text=True, capture_output=True)
        if proc.stdout:
            print(proc.stdout, end="")
        if proc.stderr:
            print(proc.stderr, end="", file=sys.stderr)
        if proc.returncode != 0:
            if "already exists" in (proc.stdout + proc.stderr).lower():
                print(f"ClawHub already has {slug}@{version}; treating as idempotent.")
                continue
            return proc.returncode
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
