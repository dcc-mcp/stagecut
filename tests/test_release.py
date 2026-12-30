"""Run the release job's publish step offline, with a shell stub for gh."""

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
BASH = shutil.which("bash")
WORKFLOW = yaml.safe_load((ROOT / ".github/workflows/release.yml").read_text("utf-8"))
STEPS = WORKFLOW["jobs"]["github-release"]["steps"]
PUBLISH = next(step["run"] for step in STEPS if "gh release upload" in step.get("run", ""))

HARNESS = r"""
set -eu
if [[ -n ${MSYSTEM:-} ]]; then
  # Match the Linux runner's LF output when using native jq under Git Bash.
  jq() { command jq -b "$@"; }
fi
RUNNER_TEMP=$PWD
TAG=v1.0.0 SOURCE_SHA=abc GITHUB_REPOSITORY=example/stagecut DEMO_PREFIX=demo
mkdir -p dist/release
(
  cd dist/release
  echo linux > linux.tar.gz
  echo windows > windows.zip
  sha256sum linux.tar.gz windows.zip > SHA256SUMS.txt
)
gh() {
  case "$1 $2" in
    "api "*) echo "$SOURCE_SHA" ;;
    "release view")
      if [[ "$*" == *" --json assets"* ]]; then
        echo "$INVENTORY"
      else
        [[ "$EXISTING" == yes ]]
      fi ;;
    "release create") [[ " $* " == *" --draft "* ]] && echo created ;;
    "release upload") echo uploaded ;;
    "release edit") [[ " $* " == *" --draft=false "* ]] && echo published ;;
    *) exit 99 ;;
  esac
}
"""


class ReleaseTest(unittest.TestCase):
    def test_release_please_tags_without_publishing(self):
        config = json.loads((ROOT / "release-please-config.json").read_text("utf-8"))
        package = config["packages"]["."]
        self.assertIs(package["draft"], True)
        self.assertIs(package["force-tag-creation"], True)

    @unittest.skipIf(os.name == "nt" and not (BASH and shutil.which("jq")), "Needs Git Bash and jq")
    def test_publish_gate(self):
        linux, windows, sums, demo, gk_mp4, gk_cover = [
            dict(name=name, size=1, state="uploaded")
            for name in (
                "linux.tar.gz",
                "windows.zip",
                "SHA256SUMS.txt",
                "demo.mp4",
                "stagecut-guidekit-web-annotation-2k.mp4",
                "stagecut-guidekit-web-annotation-2k-cover.png",
            )
        ]
        for case, assets, existing, publish in [
            ("new tag", [linux, windows, sums], False, True),
            ("existing draft", [linux, windows, sums], True, True),
            ("retry", [linux, windows, sums, demo], True, True),
            ("retry with guidekit demo", [linux, windows, sums, demo, gk_mp4, gk_cover], True, True),
            ("empty", [], False, False),
            ("missing Windows", [linux, sums], True, False),
            ("missing checksums", [linux, windows], True, False),
            ("unexpected file", [linux, windows, sums, dict(demo, name="other.mp4")], True, False),
            ("empty zip", [linux, dict(windows, size=0), sums], True, False),
            ("incomplete upload", [linux, dict(windows, state="starter"), sums], True, False),
        ]:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as tmp:
                result = subprocess.run(
                    [BASH, "-c", HARNESS + PUBLISH],
                    cwd=tmp,
                    env=dict(
                        os.environ,
                        INVENTORY=json.dumps({"assets": assets}),
                        EXISTING="yes" if existing else "no",
                    ),
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(result.returncode == 0, publish, result.stderr + result.stdout)
                self.assertEqual("created" in result.stdout, not existing)
                self.assertIn("uploaded", result.stdout)
                self.assertEqual("published" in result.stdout, publish)
