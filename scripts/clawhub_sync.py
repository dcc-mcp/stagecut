"""Validate and publish StageCut skills to ClawHub (https://clawhub.ai/)."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from package_skills import iter_registry_files
from validate_plugin import validate_clawhub_entry

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_CLI = os.environ.get("CLAWHUB_CLI_PACKAGE", "clawhub@0.24.1")


def npx_cmd(cli: str, *args: str) -> list[str]:
    npx = shutil.which("npx.cmd" if os.name == "nt" else "npx") or "npx"
    # Isolate the pinned CLI from incomplete installs in the global npx cache.
    cache = os.environ.get("npm_config_cache") or str(ROOT / "target" / "clawhub-npm")
    return [npx, "--yes", "--cache", cache, cli, "--no-input", *args]


def stage_skill(root: Path, entry: dict, destination: Path) -> dict[str, str]:
    slug = entry["slug"]
    source = root / entry["path"]
    if not (source / "SKILL.md").is_file():
        raise ValueError(f"Missing SKILL.md for {slug}")
    files = {}
    for path, rel in iter_registry_files(source):
        if any(part.startswith(".") or part == "node_modules" for part in rel.parts):
            continue
        data = path.read_bytes()
        data.decode("utf-8")  # Registry skills are text-only.
        target = destination / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
        files[rel.as_posix()] = hashlib.sha256(data).hexdigest()
    return files


def run_cli(cli: str, *args: str) -> dict:
    proc = subprocess.run(
        npx_cmd(cli, *args, "--json"),
        capture_output=True,
        encoding="utf-8",
        check=False,
    )
    if proc.returncode:
        raise RuntimeError(
            (proc.stderr or proc.stdout).strip() or f"ClawHub exited {proc.returncode}"
        )
    return json.loads(proc.stdout)


def verify_existing(cli: str, entry: dict, files: dict[str, str]) -> None:
    slug, owner, version = entry["slug"], entry["owner"], entry["version"]
    remote = run_cli(
        cli, "inspect", f"@{owner}/{slug}", "--version", version, "--files"
    )
    published = remote.get("version") or {}
    if (
        (remote.get("owner") or {}).get("handle") != owner
        or (remote.get("skill") or {}).get("slug") != slug
        or published.get("version") != version
        or {f["path"]: f["sha256"] for f in published.get("files", [])} != files
    ):
        raise RuntimeError(
            f"Cannot verify identical published files for @{owner}/{slug}@{version}"
        )


def sync_skill(args, entry: dict, folder: Path, files: dict[str, str]) -> str:
    slug, version = entry["slug"], entry["version"]
    command = [
        "publish",
        str(folder),
        "--owner",
        entry["owner"],
        "--slug",
        slug,
        "--version",
        version,
        "--changelog",
        args.changelog,
    ]
    if args.dry_run:
        command.append("--dry-run")
    try:
        result = run_cli(args.cli, *command)
    except RuntimeError as error:
        if args.dry_run or "already exists" not in str(error).lower():
            raise
        verify_existing(args.cli, entry, files)
        return "verified-existing"
    allowed = (
        {"would-publish"}
        if args.dry_run
        else {"published", "pending-publication", "submitted"}
    )
    if (
        result.get("ok") is not True
        or result.get("status") not in allowed
        or result.get("slug") != slug
        or result.get("version") != version
        or result.get("fileCount") != len(files)
    ):
        raise RuntimeError(f"Unexpected ClawHub publish response for {slug}@{version}")
    return result["status"]


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Dry-run or publish StageCut skills to ClawHub"
    )
    parser.add_argument(
        "--source-root", type=Path, default=ROOT, help="Checked-out release source"
    )
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--cli", default=DEFAULT_CLI)
    parser.add_argument("--slug", help="Retry just one skill from the manifest")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--changelog", default="Release StageCut skills")
    args = parser.parse_args()

    manifest = args.manifest or args.source_root / ".github/clawhub-skills.json"
    entries = json.loads(manifest.read_text(encoding="utf-8"))["skills"]
    if args.slug:
        entries = [e for e in entries if e["slug"] == args.slug]
    if not entries:
        parser.error("No matching ClawHub skills")
    plugin = args.source_root / "plugins/stagecut/plugin.json"
    version = json.loads(plugin.read_text(encoding="utf-8"))["version"]
    with tempfile.TemporaryDirectory(prefix="stagecut-clawhub-") as tmp:
        staged = []
        for entry in entries:
            validate_clawhub_entry(entry, version)
            folder = Path(tmp) / entry["slug"]
            folder.mkdir()
            files = stage_skill(args.source_root, entry, folder)
            staged.append((entry, folder, files))
        for entry, folder, files in staged:
            name = "@{owner}/{slug}@{version}".format(**entry)
            try:
                status = sync_skill(args, entry, folder, files)
            except (RuntimeError, ValueError, OSError) as error:
                print(f"{name}: {error}", file=sys.stderr)
                return 1
            print(f"{name}: {status} ({len(files)} files)", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
