"""Validate StageCut plugin manifests, canonical skills, and release metadata."""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PLUGIN = ROOT / "plugins" / "stagecut"
SKILLS_ROOT = PLUGIN / "skills"
AGENT_PLUGIN_SCHEMA = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json"
SLUG_RE = re.compile(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
SEMVER_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
LINK_RE = re.compile(r"\[[^\]]+\]\(([^)]+)\)")
FORBIDDEN_BINARY_EXTS = {".exe", ".dll", ".so", ".dylib", ".node"}


def cargo_version() -> str:
    raw = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    in_pkg = False
    for line in raw.splitlines():
        s = line.strip()
        if s.startswith("["):
            in_pkg = s == "[package]"
            continue
        if in_pkg:
            m = re.fullmatch(r'version\s*=\s*"([^"]+)"', s)
            if m:
                return m.group(1)
    raise ValueError("Missing [package] version in Cargo.toml")


def check_release_please_extra_files() -> None:
    """Ensure release-please never tries to bump a workflow file.

    Release Please commits version changes through the Git Data API with the
    job's GITHUB_TOKEN. That token can never write files under
    ``.github/workflows/`` (there is no permission scope that allows it), so a
    workflow path in ``extra-files`` makes every release PR fail with
    "Error adding to tree" and a merge to main produces no version PR.
    """
    config = json.loads((ROOT / "release-please-config.json").read_text(encoding="utf-8"))
    extra_files = config["packages"]["."].get("extra-files", [])
    workflow_paths = []
    for entry in extra_files:
        path = entry.get("path", "") if isinstance(entry, dict) else entry
        if isinstance(path, str) and path.startswith(".github/workflows/"):
            workflow_paths.append(path)
    if workflow_paths:
        raise ValueError(
            "release-please-config.json must not list .github/workflows/ files in "
            "extra-files; GITHUB_TOKEN cannot write them: " + ", ".join(workflow_paths)
        )


def parse_frontmatter(skill_md: Path) -> tuple[dict, str]:
    raw = skill_md.read_text(encoding="utf-8")
    parts = re.split(r"(?m)^---[ \t]*$", raw, maxsplit=2)
    if len(parts) != 3 or parts[0].strip():
        raise ValueError(f"Missing YAML frontmatter in {skill_md}")
    fm_text = parts[1]
    body = parts[2]
    try:
        import yaml  # type: ignore

        meta = yaml.safe_load(fm_text)
    except ModuleNotFoundError:
        # Minimal fallback parser when PyYAML is unavailable
        meta = _minimal_frontmatter(fm_text)
    if not isinstance(meta, dict):
        raise ValueError(f"Frontmatter must be a mapping in {skill_md}")
    return meta, body


def _minimal_frontmatter(fm_text: str) -> dict:
    meta: dict = {}
    version_match = re.search(r'(?m)^\s+version:\s*["\']?([^"\'\r\n]+)["\']?\s*$', fm_text)
    for key in ("name", "license"):
        m = re.search(rf'(?m)^{key}:\s*["\']?([^"\'\r\n]+)["\']?\s*$', fm_text)
        if m:
            meta[key] = m.group(1).strip()
    desc_m = re.search(r"(?ms)^description:\s*(?:>-\s*\n((?:[ \t]+[^\n]+\n?)+)|([^\n]+))", fm_text)
    if desc_m:
        meta["description"] = " ".join((desc_m.group(1) or desc_m.group(2)).split())
    if version_match:
        meta["metadata"] = {"dcc-mcp": {"version": version_match.group(1).strip()}}
    return meta


def check_links(md_file: Path, skill_root: Path) -> None:
    text = md_file.read_text(encoding="utf-8")
    for target in LINK_RE.findall(text):
        clean = target.strip().split("#", 1)[0]
        if not clean or clean.startswith(("http://", "https://", "mailto:")):
            continue
        resolved = (md_file.parent / clean).resolve()
        try:
            resolved.relative_to(skill_root.resolve())
        except ValueError as err:
            raise ValueError(
                f"Relative link {target!r} in {md_file.relative_to(ROOT)} escapes skill root {skill_root.name}"
            ) from err
        if not resolved.exists():
            raise ValueError(f"Broken relative link {target!r} in {md_file.relative_to(ROOT)}")


def check_plugin_components(root_plugin: dict, legacy_path: Path) -> None:
    interface = root_plugin["extensions"]["com.openai"]["interface"]
    legacy = json.loads(legacy_path.read_text(encoding="utf-8"))
    if interface != legacy["interface"]:
        raise ValueError("Portable and legacy Codex plugin interfaces must match")
    for key in ("logo", "composerIcon"):
        if not (PLUGIN / interface[key]).is_file():
            raise ValueError(f"Missing Codex {key}: {interface[key]}")

    portable = json.loads((PLUGIN / "mcp.json").read_text(encoding="utf-8"))
    if portable.get("$schema") != "https://agent-plugins.org/schemas/1.0.0/mcp.schema.json":
        raise ValueError("Invalid portable MCP schema")
    if legacy.get("mcpServers") != "./.mcp.json":
        raise ValueError("Legacy Codex manifest must declare ./.mcp.json")
    legacy_servers = json.loads((PLUGIN / ".mcp.json").read_text(encoding="utf-8"))
    server = portable["mcpServers"]["stagecut-settings"]
    if server["type"] != "stdio":
        raise ValueError("StageCut Settings must use stdio")
    if legacy_servers["mcpServers"]["stagecut-settings"] != {
        key: value for key, value in server.items() if key != "type"
    }:
        raise ValueError("Portable and legacy StageCut Settings configurations must match")
    claude = json.loads((PLUGIN / ".claude-plugin/plugin.json").read_text(encoding="utf-8"))
    claude_server = claude["mcpServers"]["stagecut-settings"]
    expected_claude = {
        "command": server["command"],
        "args": [arg.replace("${PLUGIN_ROOT}", "${CLAUDE_PLUGIN_ROOT}") for arg in server["args"]],
    }
    if claude_server != expected_claude:
        raise ValueError("Claude Code must launch the same StageCut Settings script")
    script = server["args"][-1]
    prefix = "${PLUGIN_ROOT}/"
    script_path = (PLUGIN / script.removeprefix(prefix)).resolve()
    if not (script.startswith(prefix) and script_path.is_relative_to(PLUGIN) and script_path.is_file()):
        raise ValueError("StageCut Settings entrypoint must exist inside the plugin")


def validate_clawhub_entry(entry: dict, version: str) -> None:
    slug = entry["slug"]
    if not SLUG_RE.fullmatch(slug):
        raise ValueError(f"Invalid ClawHub slug: {slug}")
    if entry.get("owner") != "loonghao":
        raise ValueError(f"Unexpected ClawHub owner for {slug}")
    if entry["path"] != f"plugins/stagecut/skills/{slug}":
        raise ValueError(f"Invalid ClawHub skill path for {slug}")
    if entry["version"] != version:
        raise ValueError(f"ClawHub version mismatch for {slug}: {entry['version']} != {version}")


def main() -> int:
    version = cargo_version()
    if not SEMVER_RE.fullmatch(version):
        raise ValueError(f"Cargo.toml version must be stable semver: {version}")

    release_manifest = json.loads((ROOT / ".release-please-manifest.json").read_text(encoding="utf-8"))
    if release_manifest.get(".") != version:
        raise ValueError("Release Please manifest version must match Cargo.toml")
    check_release_please_extra_files()

    # 1. Verify zero stray binary artifacts in repo
    for path in ROOT.rglob("*"):
        if any(p in {".git", "target", "build", "dist", "runtime"} for p in path.parts):
            continue
        if path.is_file() and path.suffix.lower() in FORBIDDEN_BINARY_EXTS:
            raise ValueError(f"Stray binary artifact in repository: {path.relative_to(ROOT)}")

    # 2. Validate plugin manifests
    plugin_manifests = [
        PLUGIN / "plugin.json",
        PLUGIN / ".claude-plugin" / "plugin.json",
        PLUGIN / ".codebuddy-plugin" / "plugin.json",
        PLUGIN / ".codex-plugin" / "plugin.json",
    ]
    root_plugin = json.loads(plugin_manifests[0].read_text(encoding="utf-8"))
    if root_plugin.get("$schema") != AGENT_PLUGIN_SCHEMA:
        raise ValueError(f"plugins/stagecut/plugin.json $schema must be {AGENT_PLUGIN_SCHEMA}")
    check_plugin_components(root_plugin, plugin_manifests[-1])

    for manifest_path in plugin_manifests:
        data = json.loads(manifest_path.read_text(encoding="utf-8"))
        if data.get("name") != "stagecut":
            raise ValueError(f"Unexpected plugin name in {manifest_path.relative_to(ROOT)}")
        if data.get("version") != version:
            raise ValueError(
                f"Version mismatch in {manifest_path.relative_to(ROOT)}: {data.get('version')} != {version}"
            )

    contract = json.loads((PLUGIN / "agent-plugin.json").read_text(encoding="utf-8"))
    if contract.get("id") != "stagecut" or contract.get("version") != version:
        raise ValueError("plugins/stagecut/agent-plugin.json id/version mismatch")

    # 3. Validate root marketplaces
    for mp_rel in (".claude-plugin/marketplace.json", ".codebuddy-plugin/marketplace.json"):
        mp = json.loads((ROOT / mp_rel).read_text(encoding="utf-8"))
        plug = mp["plugins"][0]
        if plug["source"] != "./plugins/stagecut" or plug["version"] != version:
            raise ValueError(f"Marketplace mismatch in {mp_rel}")

    agents_mp = json.loads((ROOT / ".agents/plugins/marketplace.json").read_text(encoding="utf-8"))
    if agents_mp["plugins"][0]["source"]["path"] != "./plugins/stagecut":
        raise ValueError(".agents/plugins/marketplace.json source mismatch")

    # 4. Validate canonical skills and 1:1 manifest coverage
    skill_dirs = sorted(p for p in SKILLS_ROOT.iterdir() if p.is_dir() and (p / "SKILL.md").is_file())
    canonical_paths = {p.relative_to(ROOT).as_posix() for p in skill_dirs}
    if not canonical_paths:
        raise ValueError("No skills found under plugins/stagecut/skills/")
    skill_entrypoints = [
        entry["path"] for entry in contract["entrypoints"] if entry["kind"] == "skill"
    ]
    expected_entrypoints = sorted(
        (path / "SKILL.md").relative_to(PLUGIN).as_posix() for path in skill_dirs
    )
    if sorted(skill_entrypoints) != expected_entrypoints:
        raise ValueError("agent-plugin.json must register every canonical skill once")

    clawhub_entries = json.loads((ROOT / ".github/clawhub-skills.json").read_text(encoding="utf-8"))["skills"]
    clawhub_paths = set()
    for entry in clawhub_entries:
        validate_clawhub_entry(entry, version)
        if entry["path"] in clawhub_paths:
            raise ValueError(f"Duplicate ClawHub skill path: {entry['path']}")
        clawhub_paths.add(entry["path"])
    if clawhub_paths != canonical_paths:
        raise ValueError(f"ClawHub manifest coverage mismatch: {clawhub_paths} != {canonical_paths}")

    smithery = json.loads((ROOT / ".github/smithery-skills.json").read_text(encoding="utf-8"))
    smithery_paths = {e["path"] for e in smithery["skills"]}
    if smithery_paths != canonical_paths:
        raise ValueError(f"Smithery manifest coverage mismatch: {smithery_paths} != {canonical_paths}")

    canonical_slugs = {p.name for p in skill_dirs}
    install_rs = (ROOT / "src/update/install.rs").read_text(encoding="utf-8")
    m = re.search(r"const\s+SKILLS:\s*\[&str;\s*\d+\]\s*=\s*\[(.*?)\];", install_rs, re.S)
    if not m:
        raise ValueError("Missing const SKILLS array in src/update/install.rs")
    updater_slugs = set(re.findall(r'"([^"]+)"', m.group(1)))
    if updater_slugs != canonical_slugs:
        raise ValueError(
            f"src/update/install.rs SKILLS mismatch: {sorted(updater_slugs)} != {sorted(canonical_slugs)}"
        )

    dist_cfg = json.loads((ROOT / ".github/distribution.json").read_text(encoding="utf-8"))
    for installer in dist_cfg.get("agent_installers", []):
        if installer.get("id") == "skills-cli" and "--skill '*'" not in installer.get("command", ""):
            raise ValueError(
                ".github/distribution.json skills-cli command must install all canonical skills via --skill '*'"
            )

    # Optional dcc_mcp_core validator if installed
    try:
        import dcc_mcp_core  # type: ignore
    except ModuleNotFoundError:
        dcc_mcp_core = None

    for skill_dir in skill_dirs:
        if skill_dir.is_symlink():
            raise ValueError(f"Symlink skill directory forbidden: {skill_dir}")
        skill_md = skill_dir / "SKILL.md"
        meta, _ = parse_frontmatter(skill_md)
        if meta.get("name") != skill_dir.name:
            raise ValueError(f"SKILL.md name {meta.get('name')!r} != dir {skill_dir.name!r}")
        if not meta.get("description") or len(str(meta["description"])) > 1024:
            raise ValueError(f"Invalid description in {skill_md}")
        if meta.get("license") != "MIT-0":
            raise ValueError(f"SKILL.md license must be MIT-0 for ClawHub compatibility: {skill_md}")
        skill_ver = ((meta.get("metadata") or {}).get("dcc-mcp") or {}).get("version")
        if skill_ver != version:
            raise ValueError(f"metadata.dcc-mcp.version mismatch in {skill_md}: {skill_ver} != {version}")
        if not (skill_dir / "agents" / "openai.yaml").is_file():
            raise ValueError(f"Missing agents/openai.yaml in {skill_dir.relative_to(ROOT)}")
        for md in skill_dir.rglob("*.md"):
            check_links(md, skill_dir)
        if dcc_mcp_core is not None:
            report = dcc_mcp_core.validate_skill(str(skill_dir))
            if not report.is_clean:
                raise ValueError(f"dcc_mcp_core.validate_skill failed for {skill_dir.name}: {report.issues}")

    print(
        f"Validated StageCut v{version}: {len(skill_dirs)} canonical skills, "
        f"{len(plugin_manifests) + 4} plugin/marketplace manifests, ClawHub & Smithery manifests OK"
    )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"validate_plugin.py: {exc}", file=sys.stderr)
        raise SystemExit(1)
