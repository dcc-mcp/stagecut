"""Publish staged StageCut skills via the pinned SkillHub CLI with bounded 429 retries."""

from __future__ import annotations

import argparse
import io
import json
import math
import re
import runpy
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from unittest.mock import patch

import yaml

PUBLISH_URL = "https://api.skillhub.cn/api/v1/community/skills/publish"
INTERVAL = 60
MAX_WAIT = 300
MAX_RETRIES = 2


def with_rate_limit_retry(opener):
    def open_request(request, *args, **kwargs):
        for attempt in range(MAX_RETRIES + 1):
            try:
                return opener(request, *args, **kwargs)
            except urllib.error.HTTPError as err:
                if (
                    request.full_url != PUBLISH_URL
                    or request.get_method() != "POST"
                    or err.code != 429
                ):
                    raise
                raw = err.read()
                err.close()
                restored = urllib.error.HTTPError(
                    err.url, err.code, err.msg, err.headers, io.BytesIO(raw)
                )
                try:
                    body = json.loads(raw)
                except ValueError:
                    body = {}
                wait = max(INTERVAL * (2**attempt), math.ceil(float(body.get("retryAfter", 0) or 0)))
                if attempt == MAX_RETRIES or wait > MAX_WAIT:
                    raise restored from None
                print(f"SkillHub HTTP 429; retry {attempt + 1}/{MAX_RETRIES} in {wait}s", flush=True)
                time.sleep(wait)

    return open_request


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--staged", type=Path, required=True)
    parser.add_argument("--slug", default="")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--changelog", default="Release StageCut skills")
    args = parser.parse_args()

    paths = sorted(p for p in args.staged.iterdir() if p.is_dir())
    if args.slug and args.slug != "all":
        paths = [p for p in paths if p.name == args.slug]
    if not paths:
        raise SystemExit("No staged skill matches selection")

    for idx, skill_path in enumerate(paths):
        if idx and not args.dry_run:
            time.sleep(INTERVAL)
        meta = yaml.safe_load(
            re.split(r"(?m)^---[ \t]*$", (skill_path / "SKILL.md").read_text(encoding="utf-8"), maxsplit=2)[1]
        )
        print(f"SkillHub {'dry-run' if args.dry_run else 'publish'}: {skill_path.name}@{meta['version']}", flush=True)
        argv = [str(args.cli), "publish", str(skill_path), "--host", "https://api.skillhub.cn", "--changelog", args.changelog]
        if args.dry_run:
            argv.append("--dry-run")
        with patch.object(sys, "argv", argv), patch.object(
            sys, "path", [str(args.cli.parent), *sys.path]
        ), patch.object(urllib.request, "urlopen", with_rate_limit_retry(urllib.request.urlopen)):
            runpy.run_path(str(args.cli), run_name="__main__")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
