"""Read and save the StageCut PR demo preference on the current host."""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path
from tempfile import NamedTemporaryFile
from typing import Literal, get_args

Mode = Literal["ask", "always", "never"]
MODES = get_args(Mode)


def settings_path() -> Path:
    override = os.environ.get("STAGECUT_CONFIG_DIR")
    if override:
        directory = Path(override)
        if not directory.is_absolute():
            raise ValueError("STAGECUT_CONFIG_DIR must be an absolute path.")
        return directory / "pr-demo.json"

    if sys.platform == "win32":
        config = os.environ.get("LOCALAPPDATA")
        default = Path.home() / "AppData" / "Local"
    elif sys.platform == "darwin":
        config = None
        default = Path.home() / "Library" / "Application Support"
    else:
        config = os.environ.get("XDG_CONFIG_HOME")
        default = Path.home() / ".config"

    root = Path(config) if config and Path(config).is_absolute() else default
    return root / "stagecut" / "pr-demo.json"


def preference(saved: Mode | None) -> dict:
    return {"auto_capture": saved, "effective_mode": saved or "ask"}


def read_preference(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return preference(None)

    if not isinstance(value, dict) or value.get("auto_capture") not in MODES:
        raise ValueError("Invalid StageCut PR demo preference. Save a valid mode to repair it.")
    return preference(value["auto_capture"])


def write_preference(path: Path, mode: Mode) -> dict:
    if mode not in MODES:
        raise ValueError("Mode must be ask, always, or never.")
    path.parent.mkdir(parents=True, exist_ok=True)
    target = NamedTemporaryFile(dir=path.parent, encoding="utf-8", mode="w", delete=False)
    staged = Path(target.name)
    try:
        with target:
            json.dump({"auto_capture": mode}, target)
            target.write("\n")
        staged.replace(path)
    finally:
        staged.unlink(missing_ok=True)
    return preference(mode)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("get")
    setter = commands.add_parser("set")
    setter.add_argument("mode", choices=MODES)
    args = parser.parse_args()
    try:
        path = settings_path()
        result = read_preference(path) if args.command == "get" else write_preference(path, args.mode)
    except (OSError, ValueError) as error:
        parser.exit(1, f"StageCut settings: {error}\n")
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
