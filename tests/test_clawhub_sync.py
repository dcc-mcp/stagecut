"""Exercise the release contract without submitting any skills."""

import argparse
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import clawhub_sync as sync


class ClawHubSyncTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.entry = {
            "owner": "loonghao",
            "slug": "stagecut",
            "path": "plugins/stagecut/skills/stagecut",
            "version": "0.9.0",
        }
        self.source = self.root / self.entry["path"]
        self.source.mkdir(parents=True)
        (self.source / "SKILL.md").write_bytes(b"Test")
        self.folder = self.root / "staged"
        self.files = {"SKILL.md": hashlib.sha256(b"Test").hexdigest()}
        self.args = argparse.Namespace(
            cli="clawhub", dry_run=False, changelog="Release v0.9.0"
        )

    def test_staging_keeps_portable_files_and_omits_local_artifacts(self):
        for name in ("run.cmd", "cmd.EXE", ".env", "cached.pyc", "run.py"):
            (self.source / name).write_bytes(b"test")
        files = sync.stage_skill(self.root, self.entry, self.folder)
        self.assertEqual(set(files), {"SKILL.md", "run.py"})
        self.assertEqual(files["SKILL.md"], self.files["SKILL.md"])
        self.assertTrue((self.source / "run.cmd").exists())

    def test_dry_run_reaches_cli_with_publisher_and_explicit_version(self):
        self.args.dry_run = True
        response = json.dumps(
            {
                "ok": True,
                "status": "would-publish",
                "slug": "stagecut",
                "version": "0.9.0",
                "fileCount": 1,
            }
        )
        with patch.object(
            subprocess, "run", return_value=subprocess.CompletedProcess([], 0, response)
        ) as run:
            status = sync.sync_skill(self.args, self.entry, self.folder, self.files)
        self.assertEqual(status, "would-publish")
        cmd = run.call_args.args[0]
        self.assertIn("--dry-run", cmd)
        self.assertIn("--json", cmd)
        self.assertEqual(cmd[cmd.index("--owner") + 1], "loonghao")
        self.assertEqual(cmd[cmd.index("--version") + 1], "0.9.0")

    def test_retry_checks_owner_version_and_file_hashes(self):
        conflict = RuntimeError("Version already exists")
        for handle, version, digest, matches in [
            ("loonghao", "0.9.0", self.files["SKILL.md"], True),
            ("other", "0.9.0", self.files["SKILL.md"], False),
            ("loonghao", "0.8.0", self.files["SKILL.md"], False),
            ("loonghao", "0.9.0", "different", False),
        ]:
            remote = {
                "owner": {"handle": handle},
                "skill": {"slug": "stagecut"},
                "version": {
                    "version": version,
                    "files": [{"path": "SKILL.md", "sha256": digest}],
                },
            }
            with (
                self.subTest(handle=handle, version=version, digest=digest),
                patch.object(sync, "run_cli", side_effect=[conflict, remote]) as run,
            ):
                if matches:
                    result = sync.sync_skill(
                        self.args, self.entry, self.folder, self.files
                    )
                    self.assertEqual(result, "verified-existing")
                else:
                    with self.assertRaisesRegex(RuntimeError, "Cannot verify"):
                        sync.sync_skill(self.args, self.entry, self.folder, self.files)
                run.assert_called_with(
                    "clawhub",
                    "inspect",
                    "@loonghao/stagecut",
                    "--version",
                    "0.9.0",
                    "--files",
                )

    def test_pending_review_is_distinct_from_published_and_login_errors_fail(self):
        result = {
            "ok": True,
            "status": "pending-publication",
            "slug": "stagecut",
            "version": "0.9.0",
            "fileCount": 1,
        }
        with patch.object(sync, "run_cli", return_value=result):
            self.assertEqual(
                sync.sync_skill(self.args, self.entry, self.folder, self.files),
                "pending-publication",
            )
        with (
            patch.object(sync, "run_cli", side_effect=RuntimeError("Not logged in")),
            self.assertRaisesRegex(RuntimeError, "Not logged in"),
        ):
            sync.sync_skill(self.args, self.entry, self.folder, self.files)

    def test_reject_invalid_sources_before_upload(self):
        for key, value in [
            ("path", "../other"),
            ("owner", "other"),
            ("version", "0.8.0"),
        ]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                sync.validate_clawhub_entry({**self.entry, key: value}, "0.9.0")

    def test_single_skill_retry_stages_only_tagged_files(self):
        manifest = self.root / ".github/clawhub-skills.json"
        manifest.parent.mkdir()
        entries = [self.entry, {**self.entry, "slug": "unused-skill"}]
        manifest.write_text(json.dumps({"skills": entries}), encoding="utf-8")
        plugin = self.root / "plugins/stagecut/plugin.json"
        plugin.write_text(json.dumps({"version": "0.9.0"}), encoding="utf-8")
        argv = [
            "clawhub_sync.py",
            "--source-root",
            str(self.root),
            "--slug",
            "stagecut",
            "--dry-run",
        ]
        with (
            patch.object(sys, "argv", argv),
            patch.object(sync, "sync_skill", return_value="would-publish") as call,
        ):
            self.assertEqual(sync.main(), 0)
        call.assert_called_once()
        args, entry, folder, files = call.call_args.args
        self.assertTrue(args.dry_run)
        self.assertEqual(entry, self.entry)
        self.assertEqual(files, self.files)
        self.assertFalse(folder.exists())
