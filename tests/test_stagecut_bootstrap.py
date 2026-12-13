"""Unit tests for the cross-platform StageCut Python launcher & bootstrapper."""

from __future__ import annotations

import hashlib
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parent.parent
BOOTSTRAP_PATH = ROOT / "plugins" / "stagecut" / "skills" / "stagecut" / "scripts" / "stagecut.py"

SPEC = importlib.util.spec_from_file_location("stagecut_bootstrap", BOOTSTRAP_PATH)
assert SPEC is not None and SPEC.loader is not None
stagecut_py = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(stagecut_py)


class StageCutBootstrapTests(unittest.TestCase):
    def test_parse_sha256sums_requires_exact_unique_valid_hex(self):
        good_hex = "a" * 64
        manifest = f"{good_hex} *stagecut-0.5.0-windows-x86_64.zip\n{'b'*64}  other.tar.gz\n"
        self.assertEqual(
            stagecut_py.parse_sha256sums(manifest, "stagecut-0.5.0-windows-x86_64.zip"),
            good_hex,
        )
        with self.assertRaises(ValueError):
            stagecut_py.parse_sha256sums(manifest, "missing.zip")
        dup = f"{good_hex}  a.zip\n{good_hex}  a.zip\n"
        with self.assertRaises(ValueError):
            stagecut_py.parse_sha256sums(dup, "a.zip")
        with self.assertRaises(ValueError):
            stagecut_py.parse_sha256sums("not-hex  a.zip\n", "a.zip")

    def test_is_official_url_allows_only_https_github_hosts(self):
        self.assertTrue(stagecut_py.is_official_url("https://github.com/dcc-mcp/stagecut/releases"))
        self.assertTrue(stagecut_py.is_official_url("https://objects.githubusercontent.com/file"))
        self.assertFalse(stagecut_py.is_official_url("http://github.com/dcc-mcp/stagecut/releases"))
        self.assertFalse(stagecut_py.is_official_url("https://evil.example.com/stagecut.zip"))

    def test_safe_extract_strips_single_root_and_rejects_traversal(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            exe_name = "stagecut.exe" if os.name == "nt" else "stagecut"
            archive = tmp_path / "good.zip"
            with ZipFile(archive, "w") as zf:
                zf.writestr(f"stagecut-0.5.0/{exe_name}", b"binary")
                zf.writestr("stagecut-0.5.0/avcodec-62.dll", b"dll")

            dest = tmp_path / "install"
            stagecut_py.safe_extract_archive(archive, dest)
            self.assertTrue((dest / exe_name).is_file())
            self.assertTrue((dest / "avcodec-62.dll").is_file())

            bad = tmp_path / "traversal.zip"
            with ZipFile(bad, "w") as zf:
                zf.writestr("../escape.txt", b"bad")
            with self.assertRaises(ValueError):
                stagecut_py.safe_extract_archive(bad, tmp_path / "bad_dest")

    def test_resolve_binary_prefers_env_then_skill_runtime_and_sets_ffmpeg_dir(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            exe_name = "stagecut.exe" if os.name == "nt" else "stagecut"
            rt = root / "skill" / "runtime"
            rt.mkdir(parents=True)
            bin_file = rt / exe_name
            bin_file.write_bytes(b"exe")
            if os.name == "nt":
                (rt / "avutil-60.dll").write_bytes(b"dll")
                expected_ff = rt
            else:
                (rt / "lib").mkdir()
                expected_ff = rt / "lib"

            env_bin = root / "override" / exe_name
            env_bin.parent.mkdir()
            env_bin.write_bytes(b"env")

            with patch.dict(os.environ, {"STAGECUT_BIN": str(env_bin)}, clear=False):
                resolved, _, source = stagecut_py.resolve_binary()
                self.assertEqual(resolved, env_bin)
                self.assertEqual(source, "env:STAGECUT_BIN")

            with patch.dict(os.environ, {"STAGECUT_BIN": ""}, clear=False), patch.object(
                stagecut_py, "SKILL_ROOT", root / "skill"
            ), patch.object(stagecut_py, "PLUGIN_ROOT", root / "plugin"):
                resolved, ff_dir, source = stagecut_py.resolve_binary()
                self.assertEqual(resolved, bin_file)
                self.assertEqual(ff_dir, expected_ff)
                self.assertEqual(source, "skill-runtime")

    def test_ensure_runtime_missing_without_yes_returns_plan_no_download(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with patch.dict(os.environ, {"STAGECUT_BIN": ""}, clear=False), patch.object(
                stagecut_py, "resolve_binary", return_value=(None, None, None)
            ), patch.object(stagecut_py, "_download_bytes") as dl:
                buf = io.StringIO()
                with redirect_stdout(buf):
                    rc = stagecut_py.main(["--ensure-runtime", "--install-dir", str(root / "dest"), "--json"])
                self.assertEqual(rc, 0)
                dl.assert_not_called()
                report = json.loads(buf.getvalue())
                self.assertEqual(report["status"], "missing")
                self.assertIn("--yes", report["install_command"])

    def test_install_archive_verifies_sha256_and_runs_doctor(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            exe_name = "stagecut.exe" if os.name == "nt" else "stagecut"
            archive = root / "stagecut-mock.zip"
            with ZipFile(archive, "w") as zf:
                zf.writestr(f"stagecut-pkg/{exe_name}", b"exe")
                if os.name == "nt":
                    zf.writestr("stagecut-pkg/avutil-60.dll", b"dll")
                else:
                    zf.writestr("stagecut-pkg/lib/libavutil.so.60", b"so")
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()

            dest = root / "out"
            with patch.object(stagecut_py, "run_doctor", return_value={"status": "ok", "video_formats": ["mp4", "webm"]}):
                buf = io.StringIO()
                with redirect_stdout(buf):
                    rc = stagecut_py.main([
                        "--install-archive",
                        str(archive),
                        "--sha256",
                        digest,
                        "--install-dir",
                        str(dest),
                        "--json",
                    ])
                self.assertEqual(rc, 0)
                report = json.loads(buf.getvalue())
                self.assertEqual(report["status"], "installed")
                self.assertEqual(report["sha256"], digest)
                self.assertTrue((dest / exe_name).is_file())


if __name__ == "__main__":
    unittest.main()
