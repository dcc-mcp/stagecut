"""Deterministically package StageCut Agent Plugin and individual Skills into ZIP archives."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from pathlib import PurePosixPath
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parent.parent
IGNORED_NAMES = {".DS_Store", "Thumbs.db"}
IGNORED_DIRS = {"__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache"}
IGNORED_SUFFIXES = {".pyc", ".pyo"}
ZIP_TIMESTAMP = (1980, 1, 1, 0, 0, 0)


def iter_packable_files(root_dir: Path):
    resolved_root = root_dir.resolve()
    for path in sorted(root_dir.rglob("*")):
        if path.is_symlink():
            raise ValueError(f"Refusing to package symlink: {path}")
        if not path.is_file():
            continue
        path.resolve().relative_to(resolved_root)
        rel = PurePosixPath(path.relative_to(root_dir).as_posix())
        if any(part in IGNORED_DIRS for part in rel.parts[:-1]):
            continue
        if rel.name in IGNORED_NAMES or rel.suffix.lower() in IGNORED_SUFFIXES:
            continue
        yield path, rel


def write_deterministic_zip(source_dir: Path, output_zip: Path, prefix: str = "") -> Path:
    output_zip.parent.mkdir(parents=True, exist_ok=True)
    with ZipFile(output_zip, "w", compression=ZIP_DEFLATED, compresslevel=9) as zf:
        for file_path, rel in iter_packable_files(source_dir):
            arcname = f"{prefix}/{rel.as_posix()}" if prefix else rel.as_posix()
            info = ZipInfo(filename=arcname, date_time=ZIP_TIMESTAMP)
            info.compress_type = ZIP_DEFLATED
            mode = 0o100755 if rel.suffix in {".sh", ".cmd"} else 0o100644
            info.external_attr = mode << 16
            zf.writestr(info, file_path.read_bytes())
    return output_zip


def main() -> int:
    parser = argparse.ArgumentParser(description="Package StageCut Agent Plugin and per-Skill ZIPs")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "dist")
    args = parser.parse_args()

    manifest = json.loads((ROOT / ".github/clawhub-skills.json").read_text(encoding="utf-8"))
    plugin_meta = json.loads((ROOT / "plugins/stagecut/plugin.json").read_text(encoding="utf-8"))
    version = plugin_meta["version"]

    plugin_zip = write_deterministic_zip(
        ROOT / "plugins/stagecut",
        args.out_dir / f"stagecut-agent-plugin-{version}.zip",
        prefix="stagecut",
    )
    print(f"Packaged {plugin_zip.relative_to(ROOT)}")

    for entry in manifest["skills"]:
        slug = entry["slug"]
        ver = entry["version"]
        src = ROOT / entry["path"]
        out_zip = write_deterministic_zip(src, args.out_dir / "skills" / f"{slug}-{ver}.zip")
        print(f"Packaged {out_zip.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
