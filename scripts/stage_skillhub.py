"""Stage canonical StageCut Skills with SkillHub metadata without modifying sources."""

from __future__ import annotations

import json
import re
import tempfile
from pathlib import Path

import yaml

from package_skills import iter_packable_files

ROOT = Path(__file__).resolve().parent.parent
TEXT_NOTICES = {"LICENSE", "LICENCE", "COPYING", "NOTICE"}
DISALLOWED_EXTENSIONS = {".cmd", ".bat", ".ps1", ".exe", ".dll"}


def stage(repo_root: Path, output: Path) -> None:
    manifest = json.loads((repo_root / ".github/clawhub-skills.json").read_text(encoding="utf-8"))
    for entry in manifest["skills"]:
        slug = entry["slug"]
        version = entry["version"]
        source = repo_root / entry["path"]
        raw = (source / "SKILL.md").read_text(encoding="utf-8")
        parts = re.split(r"(?m)^---[ \t]*$", raw, maxsplit=2)
        if len(parts) != 3 or parts[0].strip():
            raise ValueError(f"Missing frontmatter in {source}")
        metadata = yaml.safe_load(parts[1])
        if metadata.get("name") != slug:
            raise ValueError(f"Skill name does not match slug: {slug}")
        metadata.update(
            slug=slug,
            version=version,
            displayName=slug,
            summary=metadata["description"],
        )
        target = output / slug
        target.mkdir(parents=True, exist_ok=False)
        for src_file, rel in iter_packable_files(source):
            if rel.suffix.casefold() in DISALLOWED_EXTENSIONS:
                continue
            if rel.name.upper() in TEXT_NOTICES:
                rel = rel.with_name(rel.name + ".txt")
            dst = target / Path(rel.as_posix())
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_bytes(src_file.read_bytes())
        (target / "SKILL.md").write_text(
            "---\n" + yaml.safe_dump(metadata, allow_unicode=True, sort_keys=False) + "---" + parts[2],
            encoding="utf-8",
        )


if __name__ == "__main__":
    out_parent = ROOT / "dist" / "skillhub"
    out_parent.mkdir(parents=True, exist_ok=True)
    destination = Path(tempfile.mkdtemp(prefix="skills-", dir=out_parent))
    stage(ROOT, destination)
    print(destination)
