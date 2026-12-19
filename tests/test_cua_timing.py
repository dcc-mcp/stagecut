"""Synthetic serial requests only. No screen, app, network, or media is needed."""

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

SCRIPT = (
    Path(__file__).resolve().parents[1]
    / "plugins/stagecut/skills/stagecut/scripts/cua_timing.py"
)
spec = importlib.util.spec_from_file_location("cua_timing", SCRIPT)
timing = importlib.util.module_from_spec(spec)
spec.loader.exec_module(timing)


def stamp(ms):
    base = datetime(2020, 1, 1, tzinfo=timezone.utc)
    return (base + timedelta(milliseconds=ms)).isoformat()


def request(start, end, op="click", **fields):
    payload = {"action": op}
    if op != "snapshot":
        payload.update(x=424242, y=10)
    return {
        "status": "observed",
        "delivered": True,
        "request": payload,
        "started_utc": stamp(start),
        "utc": stamp(end),
        "elapsed": (end - start) / 1000,
        **fields,
    }


class TimingTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.events = Path(temp.name) / "private-canary.jsonl"
        self.sidecar = self.events.with_suffix(".json")
        self.geometry = self.events.with_name("geometry.json")

    def log(self, *rows):
        self.events.write_text(
            "".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8-sig"
        )

    def metadata(self, **fields):
        info = {
            "entire_log": {"lines": [2, 5], "start": stamp(0), "end": stamp(2100)},
            **fields,
        }
        self.sidecar.write_text(json.dumps(info), encoding="utf-8")

    def test_separate_clocks_actions_and_idle_gaps(self):
        self.log(
            request(0, 101, elapsed=0.1),
            request(301, 401, "snapshot"),
            request(501, 801, "move"),
        )
        report = timing.analyze(self.events)["entire_log"]
        self.assertEqual(report["utc_span_ms"], 801)
        self.assertEqual(report["utc_in_requests_ms"], 501)
        self.assertEqual(report["max_clock_difference_ms"], 1)
        self.assertEqual(report["between_requests_ms"]["sum"], 300)
        self.assertEqual(report["between_requests_percent"], 37.453)
        self.assertEqual(report["action_start_intervals_ms"]["count"], 1)
        self.assertEqual(report["action_start_intervals_ms"]["p50"], 501)
        self.assertEqual(report["mouse_transport_ms"]["sum"], 400)
        self.assertEqual(report["transport_by_action_ms"]["snapshot"]["sum"], 100)
        for name in (
            "target_execution_ms",
            "measured_wait_ms",
            "reviewed_retry_transport_ms",
        ):
            self.assertIsNone(report[name])

    def test_declared_drag_duration_is_separate_from_elapsed_and_wait(self):
        drag = {"action": "drag", "duration_ms": 320, "path": [{"x": 1}, {"x": 2}]}
        self.log(request(0, 640, request=drag), request(800, 1510, request=drag))
        full = timing.analyze(self.events)["entire_log"]
        self.assertEqual(full["requested_drag_ms"]["sum"], 640)
        self.assertEqual(full["transport_by_action_ms"]["drag"]["sum"], 1350)
        self.assertEqual(full["identical_click_or_drag_attempts"], 1)
        self.assertIsNone(full["measured_wait_ms"])

    def test_reviewed_subset_and_independent_measurement(self):
        self.log(
            {"status": "bound"},
            request(0, 100),
            request(500, 600, "snapshot"),
            request(1000, 1100),
            request(2000, 2100),
            {"status": "stopped"},
        )
        self.metadata(
            first_input_to_geometry={
                "lines": [2, 4],
                "start": stamp(0),
                "end": stamp(1100),
            },
            reviewed_identical_retries=[4],
            first_native_measurement=stamp(2200),
        )
        self.geometry.write_text(
            json.dumps({"measurement_utc": stamp(2200)}), encoding="utf-8"
        )
        result = timing.analyze(self.events, self.sidecar, self.geometry)
        full, part = result["entire_log"], result["first_input_to_geometry"]
        self.assertEqual(full["identical_click_or_drag_attempts"], 2)
        self.assertEqual(full["reviewed_retry_transport_ms"]["count"], 1)
        self.assertEqual(part["reviewed_retry_transport_ms"]["sum"], 100)
        self.assertEqual(part["utc_span_ms"], 1100)
        self.assertEqual(part["end_to_geometry_measurement_ms"], 1100)
        self.assertEqual(full["end_to_geometry_measurement_ms"], 100)
        self.geometry.write_text(
            json.dumps({"measurement_utc": stamp(2300)}), encoding="utf-8"
        )
        with self.assertRaises(ValueError):
            timing.analyze(self.events, self.sidecar, self.geometry)

    def test_no_guessed_retries_or_stale_annotations(self):
        self.log(
            {"status": "bound"},
            request(0, 100),
            request(500, 600, "move"),
            request(1000, 1100),
            request(2000, 2100),
        )
        for labels in ([2], [3], [4], [6], [5, 5], [True]):
            self.metadata(reviewed_identical_retries=labels)
            with self.subTest(labels=labels), self.assertRaises(ValueError):
                timing.analyze(self.events, self.sidecar)
        self.metadata(
            entire_log={"lines": [2, 5], "start": stamp(1), "end": stamp(2100)}
        )
        with self.assertRaises(ValueError):
            timing.analyze(self.events, self.sidecar)

    def test_reject_mismatched_method_counts(self):
        self.log(
            {"status": "bound"},
            request(0, 100),
            request(500, 600, "move"),
            request(1000, 1100),
            request(2000, 2100),
        )
        self.metadata(
            entire_log={
                "lines": [2, 5],
                "start": stamp(0),
                "end": stamp(2100),
                "methods": {"click": 4},
            }
        )
        with self.assertRaises(ValueError):
            timing.analyze(self.events, self.sidecar)

    def test_strict_gap_threshold_failures_and_missing_validation(self):
        self.log(
            request(0, 100, status="failed"),
            request(10100, 10300, delivered=False),
            request(20301, 20401),
        )
        full = timing.analyze(self.events)["entire_log"]
        self.assertEqual(full["failed_requests"], 1)
        self.assertEqual(full["validated_mouse_readbacks"], 1)
        self.assertEqual(full["gaps_over_10s_ms"]["count"], 1)
        self.assertEqual(full["gaps_over_10s_ms"]["sum"], 10001)

    def test_nearest_rank_and_empty_samples(self):
        stats = timing.distribution(reversed(range(1, 101)))
        self.assertEqual(
            [stats[key] for key in ("p50", "p90", "p95", "p99", "max")],
            [50, 90, 95, 99, 100],
        )
        self.log(request(0, 5, "snapshot"))
        full = timing.analyze(self.events)["entire_log"]
        self.assertIsNone(full["between_requests_ms"]["p99"])
        self.assertEqual(full["mouse_transport_ms"]["count"], 0)

    def test_reject_unusable_or_overlapping_clocks_and_unsupported_rows(self):
        for rows in (
            [],
            [{"status": "bound"}],
            [request(0, 100), request(99, 150)],
            [request(5, 1, elapsed=0)],
            [request(0, 1, started_utc="2020-01-01T00:00:00")],
            [request(0, 1, elapsed=-1)],
            [request(0, 1, elapsed=True)],
            [request(0, 1, elapsed=float("nan"))],
            [request(0, 1, "frame")],
            [request(0, 1), {"status": "stopped"}, request(3, 4)],
        ):
            self.log(*rows)
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                timing.analyze(self.events)

    def test_zero_length_and_equivalent_time_zones(self):
        self.log(
            request(
                0,
                0,
                started_utc="2020-01-01T00:00:00Z",
                utc="2020-01-01T01:00:00+01:00",
            )
        )
        report = timing.analyze(self.events)["entire_log"]
        self.assertEqual(report["utc_span_ms"], 0)
        self.assertIsNone(report["between_requests_percent"])

    def test_cli_never_echoes_payload_or_path_even_on_error(self):
        self.log(
            request(0, 1, title="private-canary", pid=424242, error="private-canary")
        )
        for expected in (0, 2):
            result = subprocess.run(
                [sys.executable, "-I", "-B", str(SCRIPT), str(self.events)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, expected)
            for secret in (
                "private-canary",
                "424242",
                "2020-01-01",
                str(self.events.parent),
            ):
                self.assertNotIn(secret, result.stdout + result.stderr)
            if expected == 0:
                self.assertIn("entire_log", json.loads(result.stdout))
            else:
                self.assertEqual(result.stdout, "")
            self.events.write_text("private-canary", encoding="utf-8")
