"""Validate and sync StageCut GitHub-backed skills to Smithery."""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / ".github" / "smithery-skills.json"
API_BASE = "https://api.smithery.ai"


def main() -> int:
    parser = argparse.ArgumentParser(description="Dry-run or publish StageCut skills to Smithery")
    parser.add_argument("--manifest", type=Path, default=MANIFEST)
    parser.add_argument("--publish", action="store_true")
    args = parser.parse_args()

    data = json.loads(args.manifest.read_text(encoding="utf-8"))
    namespace = data["namespace"]
    skills = data["skills"]

    for skill in skills:
        skill_dir = ROOT / skill["path"]
        if not (skill_dir / "SKILL.md").is_file():
            raise SystemExit(f"Missing SKILL.md for {skill['slug']}: {skill['path']}")
        url = f"{API_BASE}/skills/{namespace}/{skill['slug']}"
        if not args.publish:
            print(f"DRY-RUN: PUT {url} gitUrl={skill['git_url']}")
            continue

        api_key = os.environ.get("SMITHERY_API_KEY", "").strip()
        if not api_key:
            raise SystemExit("--publish requires SMITHERY_API_KEY")
        req = Request(
            url,
            data=json.dumps({"gitUrl": skill["git_url"]}).encode("utf-8"),
            headers={
                "Authorization": f"Bearer {api_key}",
                "Content-Type": "application/json",
                "Accept": "application/json",
            },
            method="PUT",
        )
        try:
            with urlopen(req, timeout=30) as resp:
                result = json.load(resp)
            print(f"Published {result.get('namespace', namespace)}/{result.get('slug', skill['slug'])}")
        except HTTPError as err:
            detail = err.read().decode("utf-8", errors="replace")
            print(f"Smithery request failed ({err.code}): {detail}", file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
