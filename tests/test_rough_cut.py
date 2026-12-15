import importlib.util
import unittest
from pathlib import Path

script = (
    Path(__file__).resolve().parents[1]
    / "plugins/stagecut/skills/stagecut/scripts/rough_cut.py"
)
spec = importlib.util.spec_from_file_location("rough_cut", script)
rough = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rough)


class TranscriptTest(unittest.TestCase):
    def test_omit_is_explicit_and_preserves_gaps(self):
        entries = rough.cues(
            "1\n00:00:00,500 --> 00:00:01,000\nUm.\n\n2\n00:00:01,200 --> 00:00:01,700\nKeep this."
        )
        info = {"duration_ms": 2000}
        self.assertEqual(rough.rough_cut(entries, set(), info, True)[2], [1])
        clips, caps, _ = rough.rough_cut(entries, {1}, info, True)
        self.assertEqual(
            [(c["start_ms"], c["end_ms"]) for c in clips], [(0, 500), (1000, 2000)]
        )
        self.assertEqual(caps[0]["start_ms"], 700)
        with self.assertRaises(ValueError):
            rough.rough_cut(entries, {3}, info, True)

    def test_ranges(self):
        parts = list(
            rough.slices({"fps": 130, "story_frames": 131, "duration_ms": 1008}, 1)
        )
        self.assertEqual(parts[0]["end_frame"], parts[1]["start_frame"])
        self.assertEqual(parts[-1]["end_frame"], 131)
        with self.assertRaises(ValueError):
            rough.cues("00:00:00,700 --> 00:00:00,100\nOops")
