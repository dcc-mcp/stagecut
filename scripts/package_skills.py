"""Deterministically package StageCut Agent Plugin, individual Skills, and offline self-contained platform bundles."""

from __future__ import annotations

import argparse
import json
import os
import posixpath
import stat
import tarfile
from pathlib import Path, PurePosixPath
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parent.parent
IGNORED_NAMES = {".DS_Store", "Thumbs.db"}
IGNORED_DIRS = {"__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache"}
IGNORED_SUFFIXES = {".pyc", ".pyo"}
REGISTRY_EXCLUDED_SUFFIXES = {".cmd", ".bat", ".ps1", ".exe", ".dll", ".so", ".dylib", ".node"}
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


def iter_registry_files(root_dir: Path):
    """Keep native launchers in the offline packages only."""
    for path, rel in iter_packable_files(root_dir):
        if rel.suffix.casefold() not in REGISTRY_EXCLUDED_SUFFIXES:
            yield path, rel


def write_zip_entry(
    zf: ZipFile,
    arcname: str,
    data: bytes,
    executable: bool = False,
    symlink: bool = False,
) -> None:
    info = ZipInfo(filename=arcname, date_time=ZIP_TIMESTAMP)
    info.create_system = 3  # Unix permissions / symlinks preserved cleanly by unzip on Linux & macOS
    if symlink:
        info.compress_type = ZIP_STORED
        info.external_attr = (stat.S_IFLNK | 0o777) << 16
    else:
        info.compress_type = ZIP_DEFLATED
        mode = 0o100755 if executable else 0o100644
        info.external_attr = mode << 16
    zf.writestr(info, data)


def write_deterministic_zip(
    source_dir: Path,
    output_zip: Path,
    prefix: str = "",
    extra_skills_dir: Path | None = None,
) -> Path:
    output_zip.parent.mkdir(parents=True, exist_ok=True)
    with ZipFile(output_zip, "w", compression=ZIP_DEFLATED, compresslevel=9) as zf:
        for file_path, rel in iter_packable_files(source_dir):
            arcname = f"{prefix}/{rel.as_posix()}" if prefix else rel.as_posix()
            is_exec = rel.suffix in {".sh", ".cmd", ".py"} or (os.name != "nt" and os.access(file_path, os.X_OK))
            write_zip_entry(zf, arcname, file_path.read_bytes(), executable=is_exec)
        if extra_skills_dir is not None and extra_skills_dir.is_dir():
            for file_path, rel in iter_packable_files(extra_skills_dir):
                arcname = f"{prefix}/skills/{rel.as_posix()}" if prefix else f"skills/{rel.as_posix()}"
                is_exec = rel.suffix in {".sh", ".cmd", ".py"} or (os.name != "nt" and os.access(file_path, os.X_OK))
                write_zip_entry(zf, arcname, file_path.read_bytes(), executable=is_exec)
    return output_zip


def _is_runtime_executable(rel: PurePosixPath, raw_mode: int = 0) -> bool:
    if rel.name == "stagecut" or rel.suffix in {".sh", ".cmd"}:
        return True
    return bool(raw_mode & 0o111)


def _validate_archive_symlink(rel: PurePosixPath, target: str) -> bytes:
    """Validate that a packaged runtime symlink is relative and stays inside the runtime root."""
    clean_target = target.replace("\\", "/")
    if not clean_target or clean_target.startswith("/"):
        raise ValueError(f"Refusing absolute runtime symlink {rel} -> {target!r}")
    parent = rel.parent.as_posix()
    joined = posixpath.normpath(posixpath.join("" if parent == "." else parent, clean_target))
    if joined in {"", "."} or joined == ".." or joined.startswith("../"):
        raise ValueError(f"Refusing escaping runtime symlink {rel} -> {target!r}")
    return clean_target.encode("utf-8")


def _strip_single_root(
    entries: list[tuple[str, bytes, bool, bool]],
) -> list[tuple[PurePosixPath, bytes, bool, bool]]:
    normalized: list[tuple[PurePosixPath, bytes, bool, bool]] = []
    for raw_name, data, is_exec, is_symlink in entries:
        clean = posixpath.normpath(raw_name.replace("\\", "/")).lstrip("/")
        if clean in {"", "."} or clean.startswith("../") or clean == "..":
            continue
        rel = PurePosixPath(clean)
        if any(part in IGNORED_DIRS for part in rel.parts[:-1]):
            continue
        if rel.name in IGNORED_NAMES or rel.suffix.lower() in IGNORED_SUFFIXES:
            continue
        normalized.append((rel, data, is_exec, is_symlink))
    if not normalized:
        raise ValueError("Runtime source contained no packable files")
    first_roots = {rel.parts[0] for rel, _, _, _ in normalized}
    if len(first_roots) == 1 and all(len(rel.parts) > 1 for rel, _, _, _ in normalized):
        normalized = [
            (PurePosixPath(*rel.parts[1:]), data, is_exec, is_symlink)
            for rel, data, is_exec, is_symlink in normalized
        ]
    validated: list[tuple[PurePosixPath, bytes, bool, bool]] = []
    for rel, data, is_exec, is_symlink in normalized:
        if is_symlink:
            data = _validate_archive_symlink(rel, data.decode("utf-8"))
        validated.append((rel, data, is_exec, is_symlink))
    return sorted(validated, key=lambda item: item[0].as_posix())


def load_runtime_entries(source: Path) -> list[tuple[PurePosixPath, bytes, bool, bool]]:
    if source.is_dir():
        raw_entries: list[tuple[str, bytes, bool, bool]] = []
        for path in sorted(source.rglob("*")):
            rel = PurePosixPath(path.relative_to(source).as_posix())
            if any(part in IGNORED_DIRS for part in rel.parts[:-1]):
                continue
            if rel.name in IGNORED_NAMES or rel.suffix.lower() in IGNORED_SUFFIXES:
                continue
            if path.is_symlink():
                target = os.readlink(path)
                raw_entries.append((rel.as_posix(), _validate_archive_symlink(rel, target), False, True))
                continue
            if not path.is_file():
                continue
            is_exec = _is_runtime_executable(rel) or (os.name != "nt" and os.access(path, os.X_OK))
            raw_entries.append((rel.as_posix(), path.read_bytes(), is_exec, False))
        if not raw_entries:
            raise ValueError(f"Runtime directory is empty: {source}")
        return sorted(
            [(PurePosixPath(p), d, e, s) for p, d, e, s in raw_entries],
            key=lambda item: item[0].as_posix(),
        )

    lower = source.name.lower()
    if lower.endswith(".zip"):
        raw_entries = []
        with ZipFile(source, "r") as src_zip:
            for info in src_zip.infolist():
                if info.is_dir():
                    continue
                mode = (info.external_attr >> 16) & 0o177777
                rel = PurePosixPath(info.filename.replace("\\", "/"))
                is_symlink = stat.S_ISLNK(mode)
                raw_entries.append(
                    (
                        info.filename,
                        src_zip.read(info.filename),
                        False if is_symlink else _is_runtime_executable(rel, mode),
                        is_symlink,
                    )
                )
        return _strip_single_root(raw_entries)

    if lower.endswith((".tar.gz", ".tgz")):
        raw_entries = []
        with tarfile.open(source, "r:gz") as tar:
            for member in tar.getmembers():
                rel = PurePosixPath(member.name.replace("\\", "/"))
                if member.issym():
                    raw_entries.append((member.name, member.linkname.encode("utf-8"), False, True))
                    continue
                if member.islnk():
                    # Hardlinks inside runtime tarballs resolve cleanly as sibling symlinks or files;
                    # skip directories and extract the referenced file bytes if available.
                    try:
                        target_member = tar.getmember(member.linkname)
                        extracted = tar.extractfile(target_member)
                    except KeyError:
                        extracted = None
                    if extracted is not None:
                        raw_entries.append(
                            (member.name, extracted.read(), _is_runtime_executable(rel, member.mode), False)
                        )
                    continue
                if not member.isfile():
                    continue
                extracted = tar.extractfile(member)
                if extracted is None:
                    continue
                raw_entries.append((member.name, extracted.read(), _is_runtime_executable(rel, member.mode), False))
        return _strip_single_root(raw_entries)

    raise ValueError(f"Unsupported runtime source format: {source}")


def offline_install_doc(version: str, platform: str) -> str:
    is_windows = platform.startswith("windows")
    runner = r"stagecut\skills\stagecut\scripts\stagecut.cmd" if is_windows else "stagecut/skills/stagecut/scripts/stagecut.sh"
    return (
        f"# StageCut Offline Self-Contained Skills Bundle ({version} · {platform})\n\n"
        "This archive contains:\n"
        "- All canonical multi-platform StageCut Agent Skills (`skills/stagecut`, `skills/pr-demo-video`, `skills/dcc-demo-video`, ...)\n"
        "- Agent Plugin manifests for Codex, Claude Code, Antigravity, Cursor, and OpenClaw\n"
        "- Prebuilt `stagecut` CLI (with embedded GuideKit 22-mark annotation engine, `stagecut guidekit web-sdk`, `scripts/web_annotate.mjs` + `@guidekit/sdk`, `edit.guidekit`, and `stagecut annotate` `marks`) + replaceable LGPL 2.1 FFmpeg 8.1 shared libraries under `runtime/`\n\n"
        "Zero internet access or extra downloads are required.\n\n"
        "## Quick Verify\n\n"
        "```sh\n"
        f"{runner} --version\n"
        f"{runner} doctor --json\n"
        "```\n\n"
        "## Install Into Your Agent\n\n"
        "- **Codex / Claude Code / Antigravity / Cursor**: extract or copy the entire `stagecut/` directory into your skills/plugins root (keeping `skills/` and `runtime/` together so `stagecut.cmd` / `stagecut.sh` resolves `runtime/` automatically).\n"
        "- **Individual Skill Copy**: if copying a single skill folder (`skills/stagecut/`), optionally copy `runtime/` beside `skills/stagecut/runtime/` or set `STAGECUT_BIN`.\n"
    )


def build_offline_bundle(
    version: str,
    platform: str,
    runtime_source: Path,
    output_zip: Path,
    guidekit_plugin: Path | None = None,
) -> Path:
    output_zip.parent.mkdir(parents=True, exist_ok=True)
    runtime_entries = load_runtime_entries(runtime_source)
    has_cli = any(rel.name in {"stagecut", "stagecut.exe"} and not is_sym for rel, _, _, is_sym in runtime_entries)
    if not has_cli:
        raise ValueError(f"Runtime source for {platform} is missing stagecut binary: {runtime_source}")

    with ZipFile(output_zip, "w", compression=ZIP_DEFLATED, compresslevel=9) as zf:
        for file_path, rel in iter_packable_files(ROOT / "plugins/stagecut"):
            is_exec = rel.suffix in {".sh", ".cmd", ".py"} or (os.name != "nt" and os.access(file_path, os.X_OK))
            write_zip_entry(zf, f"stagecut/{rel.as_posix()}", file_path.read_bytes(), executable=is_exec)
        if guidekit_plugin is not None and (guidekit_plugin / "skills").is_dir():
            for file_path, rel in iter_packable_files(guidekit_plugin / "skills"):
                is_exec = rel.suffix in {".sh", ".cmd", ".py"} or (os.name != "nt" and os.access(file_path, os.X_OK))
                write_zip_entry(zf, f"stagecut/skills/{rel.as_posix()}", file_path.read_bytes(), executable=is_exec)
        for rel, data, is_exec, is_sym in runtime_entries:
            write_zip_entry(
                zf,
                f"stagecut/runtime/{rel.as_posix()}",
                data,
                executable=is_exec,
                symlink=is_sym,
            )
        write_zip_entry(zf, "stagecut/INSTALL.md", offline_install_doc(version, platform).encode("utf-8"))
    return output_zip


def parse_platform_arg(raw: str) -> tuple[str, Path]:
    if "=" not in raw:
        raise argparse.ArgumentTypeError(f"Expected PLATFORM=PATH, got {raw!r}")
    platform, path_str = raw.split("=", 1)
    platform = platform.strip()
    path = Path(path_str.strip())
    if not platform or not path.exists():
        raise argparse.ArgumentTypeError(f"Invalid platform or missing runtime path: {raw!r}")
    return platform, path


def main() -> int:
    parser = argparse.ArgumentParser(description="Package StageCut Agent Plugin, per-Skill ZIPs, and offline platform bundles")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "dist")
    parser.add_argument(
        "--runtime-archive",
        dest="runtimes",
        action="append",
        type=parse_platform_arg,
        default=[],
        metavar="PLATFORM=ARCHIVE",
        help="Bundle a prebuilt platform runtime archive (.zip/.tar.gz) into stagecut-skills-bundle-<ver>-<platform>.zip",
    )
    parser.add_argument(
        "--runtime-dir",
        dest="runtimes",
        action="append",
        type=parse_platform_arg,
        default=[],
        metavar="PLATFORM=DIR",
        help="Bundle an unpacked runtime directory into stagecut-skills-bundle-<ver>-<platform>.zip",
    )
    parser.add_argument(
        "--guidekit-plugin",
        type=Path,
        default=None,
        help="Optional GuideKit Agent Plugin directory (e.g. ../guidekit/plugins/guidekit) whose skills are co-bundled into offline bundles",
    )
    parser.add_argument(
        "--guidekit-web-sdk",
        type=Path,
        default=None,
        help="Optional @guidekit/sdk directory (e.g. ../guidekit/packages/guidekit-js) to sync into skills/stagecut/scripts/guidekit-sdk before packaging",
    )
    args = parser.parse_args()

    if args.guidekit_web_sdk is not None:
        sdk_dest = ROOT / "plugins/stagecut/skills/stagecut/scripts/guidekit-sdk"
        sdk_dest.mkdir(parents=True, exist_ok=True)
        for name in ("index.mjs", "dom.mjs", "canvas.mjs", "index.d.ts", "package.json"):
            src_f = args.guidekit_web_sdk / name
            if not src_f.is_file():
                raise FileNotFoundError(f"Missing GuideKit Web SDK file: {src_f}")
            (sdk_dest / name).write_bytes(src_f.read_bytes())

    manifest = json.loads((ROOT / ".github/clawhub-skills.json").read_text(encoding="utf-8"))
    plugin_meta = json.loads((ROOT / "plugins/stagecut/plugin.json").read_text(encoding="utf-8"))
    version = plugin_meta["version"]

    extra_skills = (
        args.guidekit_plugin / "skills"
        if args.guidekit_plugin is not None and (args.guidekit_plugin / "skills").is_dir()
        else None
    )
    plugin_zip = write_deterministic_zip(
        ROOT / "plugins/stagecut",
        args.out_dir / f"stagecut-agent-plugin-{version}.zip",
        prefix="stagecut",
        extra_skills_dir=extra_skills,
    )
    print(f"Packaged {plugin_zip}")

    for entry in manifest["skills"]:
        slug = entry["slug"]
        ver = entry["version"]
        src = ROOT / entry["path"]
        out_zip = write_deterministic_zip(src, args.out_dir / "skills" / f"{slug}-{ver}.zip")
        print(f"Packaged {out_zip}")

    for platform, runtime_source in args.runtimes:
        bundle_zip = build_offline_bundle(
            version,
            platform,
            runtime_source,
            args.out_dir / f"stagecut-skills-bundle-{version}-{platform}.zip",
            guidekit_plugin=args.guidekit_plugin,
        )
        print(f"Packaged offline bundle {bundle_zip}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
