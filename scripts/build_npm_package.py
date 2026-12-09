"""Stage the canonical StageCut Agent Skills suite as a publishable npm package."""

from __future__ import annotations

import argparse
import json
import shutil
from pathlib import Path

from package_skills import iter_packable_files

ROOT = Path(__file__).resolve().parent.parent


def main() -> int:
    parser = argparse.ArgumentParser(description="Build @dcc-mcp/stagecut-skills npm staging folder")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "dist" / "npm")
    args = parser.parse_args()

    dist = json.loads((ROOT / ".github/distribution.json").read_text(encoding="utf-8"))
    plugin = json.loads((ROOT / "plugins/stagecut/plugin.json").read_text(encoding="utf-8"))
    clawhub = json.loads((ROOT / ".github/clawhub-skills.json").read_text(encoding="utf-8"))

    out = args.out_dir
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True, exist_ok=True)

    for entry in clawhub["skills"]:
        src = ROOT / entry["path"]
        dst_root = out / "skills" / entry["slug"]
        for src_file, rel in iter_packable_files(src):
            dst = dst_root / Path(rel.as_posix())
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src_file, dst)

    pkg = {
        "name": dist["npm"]["package"],
        "version": plugin["version"],
        "description": plugin["description"],
        "keywords": sorted({*plugin["keywords"], "agent-skills", "skills", "ai-agent", "claude-code", "codex"}),
        "license": "MIT-0",
        "author": f"{dist['publisher']['name']} ({dist['publisher']['url']})",
        "homepage": dist["repository"],
        "repository": {
            "type": "git",
            "url": f"git+{dist['repository']}.git",
            "directory": "plugins/stagecut",
        },
        "bugs": {"url": f"{dist['repository']}/issues"},
        "publishConfig": {
            "access": dist["npm"]["access"],
            "registry": dist["npm"]["registry"],
        },
        "files": ["skills", "agent-installers.json", "README.md", "LICENSE"],
    }
    (out / "package.json").write_text(json.dumps(pkg, indent=2) + "\n", encoding="utf-8")
    (out / "agent-installers.json").write_text(
        json.dumps(dist["agent_installers"], indent=2) + "\n", encoding="utf-8"
    )
    shutil.copy2(ROOT / "LICENSE", out / "LICENSE")
    (out / "README.md").write_text(
        f"# {dist['npm']['package']}\n\n"
        f"{plugin['description']}\n\n"
        f"## Install\n\n"
        f"```bash\nnpm install {dist['npm']['package']}\n```\n\n"
        f"Or install directly with the universal Agent Skills CLI:\n\n"
        f"```bash\nnpx --yes {dist['skills_cli']['package']} add {dist['skills_cli']['repository']} --skill stagecut pr-demo-video dcc-demo-video\n```\n",
        encoding="utf-8",
    )
    print(f"Staged npm package {pkg['name']}@{pkg['version']} in {out.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
