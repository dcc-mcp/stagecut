#!/usr/bin/env python3
"""Cross-platform StageCut launcher and consent-gated runtime bootstrapper.

Works everywhere — including pure-text SkillHub/ClawHub/Smithery installs where
`.cmd` and prebuilt binaries are excluded — using Python 3's standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import posixpath
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path, PurePosixPath
from zipfile import ZipFile

REPO_SLUG = "dcc-mcp/stagecut"
RELEASES_URL = f"https://github.com/{REPO_SLUG}/releases"
LATEST_RELEASE_API = f"https://api.github.com/repos/{REPO_SLUG}/releases/latest"
OFFICIAL_HOSTS = frozenset({
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
})
SEMVER_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
SHA256_HEX_RE = re.compile(r"^[0-9a-fA-F]{64}$")
MAX_DOWNLOAD_BYTES = 128 * 1024 * 1024
MAX_ARCHIVE_ENTRIES = 4096

SCRIPT_DIR = Path(__file__).resolve().parent
SKILL_ROOT = SCRIPT_DIR.parent
PLUGIN_ROOT = SCRIPT_DIR.parents[2] if len(SCRIPT_DIR.parents) >= 3 else SKILL_ROOT
REPO_ROOT = SCRIPT_DIR.parents[4] if len(SCRIPT_DIR.parents) >= 5 else SKILL_ROOT


def platform_target() -> tuple[str, str, str]:
    """Return (platform_slug, archive_ext, executable_name) for official StageCut releases."""
    sys_name = platform.system().lower()
    machine = platform.machine().lower()
    if sys_name == "windows" and machine in {"amd64", "x86_64"}:
        return ("windows-x86_64", "zip", "stagecut.exe")
    if sys_name == "linux" and machine in {"x86_64", "amd64"}:
        return ("linux-x86_64", "tar.gz", "stagecut")
    if sys_name == "darwin" and machine in {"arm64", "aarch64"}:
        return ("macos-arm64", "tar.gz", "stagecut")
    raise RuntimeError(f"No official StageCut archive for platform {sys_name}/{machine}")


def is_official_url(url: str) -> bool:
    parsed = urllib.parse.urlparse(url)
    return parsed.scheme == "https" and (parsed.hostname or "").lower() in OFFICIAL_HOSTS


class _OfficialRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):  # type: ignore[override]
        target = urllib.parse.urljoin(req.full_url, newurl)
        if not is_official_url(target):
            raise RuntimeError(f"Refusing redirect to non-official host: {target}")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def _download_bytes(url: str, max_bytes: int = MAX_DOWNLOAD_BYTES) -> bytes:
    if not is_official_url(url):
        raise RuntimeError(f"Refusing non-official download URL: {url}")
    opener = urllib.request.build_opener(_OfficialRedirectHandler)
    req = urllib.request.Request(
        url,
        headers={
            "Accept": "application/vnd.github+json, application/octet-stream",
            "User-Agent": "stagecut-skill-bootstrap/1.0",
        },
    )
    with opener.open(req, timeout=60) as resp:
        final_url = resp.geturl()
        if not is_official_url(final_url):
            raise RuntimeError(f"Final URL host is not official: {final_url}")
        chunks: list[bytes] = []
        total = 0
        while True:
            chunk = resp.read(65536)
            if not chunk:
                break
            total += len(chunk)
            if total > max_bytes:
                raise RuntimeError(f"Download exceeds {max_bytes // (1024 * 1024)} MiB limit: {url}")
            chunks.append(chunk)
        return b"".join(chunks)


def parse_sha256sums(manifest_text: str, asset_name: str) -> str:
    """Return the unique lowercase SHA-256 hex digest for asset_name."""
    matches: list[str] = []
    for line in manifest_text.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        parts = stripped.split(maxsplit=1)
        if len(parts) != 2:
            continue
        digest, fname = parts[0].strip(), parts[1].strip().lstrip("*")
        if fname == asset_name:
            matches.append(digest)
    if len(matches) != 1:
        raise ValueError(f"Expected exactly one SHA256 entry for {asset_name}, found {len(matches)}")
    hex_digest = matches[0].lower()
    if not SHA256_HEX_RE.fullmatch(hex_digest):
        raise ValueError(f"Invalid SHA256 hex digest for {asset_name}")
    return hex_digest


def default_install_dir() -> Path:
    return Path.home() / ".local" / "stagecut"


def _exe_name() -> str:
    return "stagecut.exe" if os.name == "nt" else "stagecut"


def _ffmpeg_dir_for_runtime(runtime_dir: Path) -> Path | None:
    if os.name == "nt":
        return runtime_dir if any(runtime_dir.glob("*.dll")) else None
    lib_dir = runtime_dir / "lib"
    if lib_dir.is_dir():
        return lib_dir
    if any(runtime_dir.glob("lib*.so*")) or any(runtime_dir.glob("lib*.dylib")):
        return runtime_dir
    return None


def _ffmpeg_dir_for_binary(binary: Path) -> Path | None:
    """Find a co-located or adjacent runtime for an explicitly selected binary."""
    candidates = [
        binary.parent,
        binary.parent / "lib",
        binary.parent / "runtime",
        binary.parent.parent / "lib",
        binary.parent.parent / "runtime",
        binary.parent.parent / "runtime" / "stagecut-windows-x64",
    ]
    for candidate in candidates:
        ffmpeg_dir = _ffmpeg_dir_for_runtime(candidate)
        if ffmpeg_dir is not None:
            return ffmpeg_dir
    return None


def resolve_binary(install_dir: Path | None = None) -> tuple[Path | None, Path | None, str | None]:
    """Locate (binary_path, ffmpeg_dir, source_label) cleanly."""
    exe = _exe_name()
    env_bin = os.environ.get("STAGECUT_BIN", "").strip()
    if env_bin:
        p = Path(env_bin).resolve()
        if p.is_file():
            return p, _ffmpeg_dir_for_binary(p), "env:STAGECUT_BIN"

    candidates: list[tuple[Path, str]] = [
        (SKILL_ROOT / "runtime" / exe, "skill-runtime"),
        (PLUGIN_ROOT / "runtime" / exe, "plugin-runtime"),
    ]
    if install_dir is not None:
        candidates.append((install_dir / exe, "custom-install-dir"))
    candidates.append((default_install_dir() / exe, "user-local"))

    sys_tag = "windows" if os.name == "nt" else ("macos" if sys.platform == "darwin" else "linux")
    mach = platform.machine().lower()
    arch_tag = "arm64" if mach in {"arm64", "aarch64"} else "x64"
    candidates.extend([
        (REPO_ROOT / "runtime" / f"stagecut-{sys_tag}-{arch_tag}" / exe, "repo-runtime"),
        (REPO_ROOT / "target" / "release" / exe, "repo-release"),
    ])

    for cand, label in candidates:
        if cand.is_file():
            return cand, _ffmpeg_dir_for_runtime(cand.parent), label

    which_bin = shutil.which(exe)
    if which_bin:
        wb = Path(which_bin)
        return wb, _ffmpeg_dir_for_runtime(wb.parent), "PATH"

    local_bin = Path.home() / ".local" / "bin" / exe
    if local_bin.is_file():
        return local_bin, _ffmpeg_dir_for_runtime(local_bin.parent), "user-local-bin"

    return None, None, None


def _build_env(ffmpeg_dir: Path | None) -> dict[str, str]:
    env = os.environ.copy()
    if ffmpeg_dir and not env.get("STAGECUT_FFMPEG_DIR"):
        env["STAGECUT_FFMPEG_DIR"] = str(ffmpeg_dir)
    return env


def run_doctor(binary: Path, ffmpeg_dir: Path | None) -> dict | None:
    proc = subprocess.run(
        [str(binary), "doctor", "--json"],
        env=_build_env(ffmpeg_dir),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode != 0:
        return None
    try:
        return json.loads(proc.stdout)
    except json.JSONDecodeError:
        return None


def _normalize_archive_members(raw_entries: list[tuple[str, bytes | None, bool, bool]]) -> list[tuple[PurePosixPath, bytes, bool]]:
    """Validate members (no symlinks, no traversal) and strip a single top-level directory."""
    if len(raw_entries) > MAX_ARCHIVE_ENTRIES:
        raise ValueError(f"Archive exceeds {MAX_ARCHIVE_ENTRIES} entries")
    cleaned: list[tuple[PurePosixPath, bytes, bool]] = []
    for raw_name, data, is_exec, is_symlink in raw_entries:
        if is_symlink:
            raise ValueError(f"Refusing symlink in archive: {raw_name}")
        norm = posixpath.normpath(raw_name.replace("\\", "/"))
        if norm in {"", "."}:
            continue
        if norm.startswith("/") or norm.startswith("../") or norm == ".." or ":" in norm.split("/")[0]:
            raise ValueError(f"Refusing unsafe archive path: {raw_name}")
        if data is None:
            continue
        cleaned.append((PurePosixPath(norm), data, is_exec))

    if not cleaned:
        raise ValueError("Archive contained no files")

    first_parts = {rel.parts[0] for rel, _, _ in cleaned}
    if len(first_parts) == 1 and all(len(rel.parts) > 1 for rel, _, _ in cleaned):
        cleaned = [(PurePosixPath(*rel.parts[1:]), data, is_exec) for rel, data, is_exec in cleaned]
    return cleaned


def safe_extract_archive(archive_path: Path, dest_dir: Path) -> list[Path]:
    """Safely extract a .zip or .tar.gz archive into dest_dir."""
    lower = archive_path.name.lower()
    raw_entries: list[tuple[str, bytes | None, bool, bool]] = []
    if lower.endswith(".zip"):
        with ZipFile(archive_path, "r") as zf:
            for info in zf.infolist():
                is_symlink = ((info.external_attr >> 16) & 0o170000) == 0o120000
                if info.is_dir():
                    raw_entries.append((info.filename, None, False, is_symlink))
                else:
                    mode = (info.external_attr >> 16) & 0o777
                    is_exec = bool(mode & 0o111) or info.filename.endswith(("/stagecut", "stagecut"))
                    raw_entries.append((info.filename, zf.read(info.filename), is_exec, is_symlink))
    elif lower.endswith((".tar.gz", ".tgz")):
        with tarfile.open(archive_path, "r:gz") as tf:
            for member in tf.getmembers():
                is_symlink = member.issym() or member.islnk()
                if member.isdir():
                    raw_entries.append((member.name, None, False, is_symlink))
                elif member.isfile():
                    extracted = tf.extractfile(member)
                    data = extracted.read() if extracted is not None else b""
                    is_exec = bool(member.mode & 0o111) or member.name.endswith(("/stagecut", "stagecut"))
                    raw_entries.append((member.name, data, is_exec, is_symlink))
                else:
                    raw_entries.append((member.name, None, False, is_symlink))
    else:
        raise ValueError(f"Unsupported archive format: {archive_path.name}")

    entries = _normalize_archive_members(raw_entries)
    resolved_dest = dest_dir.resolve()
    dest_dir.mkdir(parents=True, exist_ok=True)
    written: list[Path] = []
    for rel, data, is_exec in entries:
        out_path = (dest_dir / Path(rel.as_posix())).resolve()
        out_path.relative_to(resolved_dest)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(data)
        if os.name != "nt" and (is_exec or rel.name == "stagecut"):
            os.chmod(out_path, 0o755)
        written.append(out_path)
    return written


def _resolve_latest_version() -> str:
    data = json.loads(_download_bytes(LATEST_RELEASE_API, max_bytes=2 * 1024 * 1024).decode("utf-8"))
    tag = str(data.get("tag_name") or "").strip()
    version = tag.removeprefix("v")
    if not SEMVER_RE.fullmatch(version):
        raise RuntimeError(f"Unexpected latest stable tag from GitHub: {tag!r}")
    return version


def _verify_file_sha256(path: Path, expected_hex: str) -> str:
    actual = hashlib.sha256(path.read_bytes()).hexdigest().lower()
    if actual != expected_hex.lower():
        raise RuntimeError(f"SHA256 mismatch for {path.name}: expected {expected_hex}, got {actual}")
    return actual


def handle_ensure_runtime(args: argparse.Namespace) -> int:
    install_dir = Path(args.install_dir).expanduser().resolve() if args.install_dir else default_install_dir()
    plat, ext, exe = platform_target()
    binary, ffmpeg_dir, source = resolve_binary(install_dir)

    if binary is not None and not args.force:
        doctor = run_doctor(binary, ffmpeg_dir)
        payload = {
            "status": "ready" if doctor is not None else "installed_doctor_failed",
            "binary": str(binary),
            "ffmpeg_dir": str(ffmpeg_dir) if ffmpeg_dir else None,
            "source": source,
            "doctor": doctor,
        }
        print(json.dumps(payload, ensure_ascii=False))
        return 0 if doctor is not None else 1

    if not args.yes:
        payload = {
            "status": "missing",
            "platform": plat,
            "archive_ext": ext,
            "install_dir": str(install_dir),
            "releases_url": RELEASES_URL,
            "install_command": f"python {Path(__file__).name} --ensure-runtime --yes --json",
            "message": "StageCut runtime is not installed. Ask user consent, then re-run with --yes.",
        }
        print(json.dumps(payload, ensure_ascii=False))
        return 0

    version = args.version.removeprefix("v") if args.version else _resolve_latest_version()
    if not SEMVER_RE.fullmatch(version):
        raise ValueError(f"Invalid stable semver version: {version!r}")

    asset_name = f"stagecut-{version}-{plat}.{ext}"
    sums_url = f"{RELEASES_URL}/download/v{version}/SHA256SUMS.txt"
    asset_url = f"{RELEASES_URL}/download/v{version}/{asset_name}"

    sums_text = _download_bytes(sums_url, max_bytes=1024 * 1024).decode("utf-8")
    expected_sha = parse_sha256sums(sums_text, asset_name)
    archive_bytes = _download_bytes(asset_url)

    with tempfile.TemporaryDirectory(prefix="stagecut-install-") as tmp:
        archive_path = Path(tmp) / asset_name
        archive_path.write_bytes(archive_bytes)
        _verify_file_sha256(archive_path, expected_sha)
        safe_extract_archive(archive_path, install_dir)

    installed_bin = install_dir / exe
    if not installed_bin.is_file():
        raise RuntimeError(f"Expected binary missing after extraction: {installed_bin}")
    installed_ffmpeg = _ffmpeg_dir_for_runtime(install_dir)
    doctor = run_doctor(installed_bin, installed_ffmpeg)
    payload = {
        "status": "installed" if doctor is not None else "installed_doctor_failed",
        "version": version,
        "platform": plat,
        "sha256": expected_sha,
        "binary": str(installed_bin),
        "ffmpeg_dir": str(installed_ffmpeg) if installed_ffmpeg else None,
        "doctor": doctor,
    }
    print(json.dumps(payload, ensure_ascii=False))
    return 0 if doctor is not None else 1


def handle_install_archive(args: argparse.Namespace) -> int:
    archive_path = Path(args.install_archive).expanduser().resolve()
    if not archive_path.is_file():
        raise FileNotFoundError(f"Archive not found: {archive_path}")
    install_dir = Path(args.install_dir).expanduser().resolve() if args.install_dir else default_install_dir()

    actual_sha = hashlib.sha256(archive_path.read_bytes()).hexdigest().lower()
    if args.sha256:
        if not SHA256_HEX_RE.fullmatch(args.sha256.strip()):
            raise ValueError("Invalid --sha256 hex digest")
        if actual_sha != args.sha256.strip().lower():
            raise RuntimeError(f"SHA256 mismatch: expected {args.sha256}, got {actual_sha}")

    safe_extract_archive(archive_path, install_dir)
    exe = _exe_name()
    installed_bin = install_dir / exe
    if not installed_bin.is_file():
        raise RuntimeError(f"Expected binary missing after extraction: {installed_bin}")
    installed_ffmpeg = _ffmpeg_dir_for_runtime(install_dir)
    doctor = run_doctor(installed_bin, installed_ffmpeg)
    payload = {
        "status": "installed" if doctor is not None else "installed_doctor_failed",
        "archive": str(archive_path),
        "sha256": actual_sha,
        "binary": str(installed_bin),
        "ffmpeg_dir": str(installed_ffmpeg) if installed_ffmpeg else None,
        "doctor": doctor,
    }
    print(json.dumps(payload, ensure_ascii=False))
    return 0 if doctor is not None else 1


def main(argv: list[str] | None = None) -> int:
    args_list = list(sys.argv[1:] if argv is None else argv)
    if args_list and args_list[0] in {"--ensure-runtime", "--install-archive"}:
        parser = argparse.ArgumentParser(prog="stagecut.py", description=__doc__)
        parser.add_argument("--ensure-runtime", action="store_true", help="Check or install verified StageCut runtime")
        parser.add_argument("--install-archive", type=str, help="Install from a local StageCut runtime archive")
        parser.add_argument("--sha256", type=str, help="Expected SHA-256 digest for --install-archive")
        parser.add_argument("--version", type=str, help="Pin exact release semver (default: latest release)")
        parser.add_argument("--install-dir", type=str, help="Target runtime directory (default: ~/.local/stagecut)")
        parser.add_argument("--force", action="store_true", help="Reinstall even if already present")
        parser.add_argument("--yes", action="store_true", help="Confirm user consent for downloading runtime")
        parser.add_argument("--json", action="store_true", help="Emit JSON output (always JSON for setup modes)")
        parsed = parser.parse_args(args_list)
        try:
            if parsed.install_archive:
                return handle_install_archive(parsed)
            return handle_ensure_runtime(parsed)
        except Exception as exc:
            print(json.dumps({"status": "error", "error": str(exc)}, ensure_ascii=False), file=sys.stderr)
            return 1

    binary, ffmpeg_dir, _ = resolve_binary()
    if binary is None:
        print(
            "stagecut binary not found. Run `python scripts/stagecut.py --ensure-runtime --json` "
            "(then `--yes` after user consent) or install an offline bundle from "
            f"{RELEASES_URL}.",
            file=sys.stderr,
        )
        return 127

    proc = subprocess.run([str(binary), *args_list], env=_build_env(ffmpeg_dir))
    return proc.returncode


if __name__ == "__main__":
    raise SystemExit(main())
