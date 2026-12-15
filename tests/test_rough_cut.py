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

    def test_shortens_only_internal_gaps_and_keeps_reading_time(self):
        items = [(600, 1800, "First"), (2800, 3600, "嗯。"), (3800, 4800, "Last")]
        info = {"duration_ms": 6300}
        clips, caps, fillers = rough.rough_cut(items, set(), info, True, 1000, 301)
        self.assertEqual(fillers, [2])
        self.assertEqual(
            [(c["start_ms"], c["end_ms"]) for c in clips], [(0, 1950), (2649, 6300)]
        )
        self.assertEqual(
            [(c["start_ms"], c["end_ms"]) for c in caps],
            [(600, 1800), (2101, 2901), (3101, 4101)],
        )
        self.assertTrue(all(clip["audio_gain"] == 1 for clip in clips))
        self.assertEqual(len(rough.rough_cut(items, set(), info, True)[0]), 1)

    def test_omission_touching_two_gap_cuts_leaves_no_empty_clips(self):
        items = [(0, 500, "A"), (1800, 2100, "Um"), (3400, 3700, "B")]
        clips, captions, _ = rough.rough_cut(
            items, {2}, {"duration_ms": 4000}, False, 1000, 0
        )
        self.assertEqual(
            [(c["start_ms"], c["end_ms"]) for c in clips], [(0, 500), (3400, 4000)]
        )
        self.assertEqual(captions[-1], {"start_ms": 500, "end_ms": 800, "text": "B"})
        self.assertTrue(all(clip["audio_gain"] == 0 for clip in clips))
        cuts = rough.planned_cuts(items, {2}, 1000, 0)
        self.assertEqual([c["kind"] for c in cuts], ["gap", "cue", "gap"])
        self.assertEqual(sum(c["end_ms"] - c["start_ms"] for c in cuts), 2900)

    def test_invalid_gap_settings_and_blank_input_fail(self):
        items = [(0, 500, "A")]
        for minimum, keep in [(0, 0), (500, -10), (500, 500), (-1, 250)]:
            with self.assertRaises(ValueError):
                rough.planned_cuts(items, set(), minimum, keep)
        with self.assertRaises(ValueError):
            rough.planned_cuts([], set())
