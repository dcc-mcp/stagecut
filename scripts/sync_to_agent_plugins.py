"""Sync the canonical StageCut skill into a local dcc-mcp-agent-plugins checkout."""

from __future__ import annotations

import argparse
import re
import shutil
from pathlib import Path

from package_skills import iter_packable_files

ROOT = Path(__file__).resolve().parent.parent
SRC_SKILL = ROOT / "plugins" / "stagecut" / "skills" / "stagecut"


def sync(target_repo: Path, suite_version: str | None = None) -> Path:
    dest = target_repo / "plugins" / "dcc-mcp" / "skills" / "stagecut"
    if dest.exists():
        shutil.rmtree(dest)
    dest.mkdir(parents=True, exist_ok=True)
    for src_file, rel in iter_packable_files(SRC_SKILL):
        out_path = dest / Path(rel.as_posix())
        out_path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src_file, out_path)

    skill_md = dest / "SKILL.md"
    text = skill_md.read_text(encoding="utf-8")
    text = text.replace(
        "https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut/SKILL.md",
        "https://github.com/dcc-mcp/dcc-mcp-agent-plugins/blob/main/plugins/dcc-mcp/skills/stagecut/SKILL.md",
    )
    if suite_version:
        text = re.sub(
            r'(?m)^(\s+version:\s*)"[^"]+"',
            rf'\1"{suite_version}"',
            text,
            count=1,
        )
    skill_md.write_text(text, encoding="utf-8")
    return dest


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent_plugins_repo", type=Path)
    parser.add_argument("--suite-version", default=None, help="Override metadata.dcc-mcp.version to match plugin suite")
    args = parser.parse_args()
    dest = sync(args.agent_plugins_repo.resolve(), args.suite_version)
    print(f"Synced canonical stagecut skill to {dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
