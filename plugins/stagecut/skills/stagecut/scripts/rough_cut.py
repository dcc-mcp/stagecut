"""Optional, standard-library transcript rough cut and frame-exact preview planner."""

import argparse
import json
import math
import os
import re
import subprocess
import tempfile
from pathlib import Path

FILLERS = {"um", "uh", "erm", "嗯", "呃"}
STAMP = re.compile(r"(\d{2,}):([0-5]\d):([0-5]\d)[,.](\d{3})")


def timestamp(value):
    match = STAMP.fullmatch(value.strip())
    if not match:
        raise ValueError(f"Invalid subtitle time {value!r}")
    h, m, s, ms = map(int, match.groups())
    return ((h * 60 + m) * 60 + s) * 1000 + ms


def cues(raw):
    result = []
    last = 0
    for index, block in enumerate(
        re.split(r"\n[ \t]*\n+", raw.replace("\r\n", "\n").strip()), 1
    ):
        lines = block.splitlines()
        if lines and lines[0].strip().isdigit():
            lines.pop(0)
        if len(lines) < 2 or lines[0].count("-->") != 1:
            raise ValueError(f"Invalid SRT cue {index}")
        start, end = map(timestamp, lines[0].split("-->"))
        text = " ".join(lines[1:]).strip()
        if not text or start < last or end <= start:
            raise ValueError(f"Invalid or overlapping cue {index}")
        result.append((start, end, text))
        last = end
    return result


def planned_cuts(entries, skip, min_gap_ms=None, keep_gap_ms=300):
    """List exact half-open source cuts. Omitted cues never count as pauses."""
    if not entries:
        raise ValueError("A transcript needs at least one cue")
    if not skip <= set(range(1, len(entries) + 1)):
        raise ValueError("Unknown cue number")
    if len(skip) == len(entries):
        raise ValueError("Select at least one cue to retain")
    if min_gap_ms is not None and not 0 <= keep_gap_ms < min_gap_ms:
        raise ValueError("Expected 0 <= keep-gap-ms < min-gap-ms")
    cuts = []
    for index, (start, end, _) in enumerate(entries, 1):
        if index > 1 and min_gap_ms is not None:
            previous = entries[index - 2][1]
            if start - previous >= min_gap_ms:
                # Retain rest on both sides so the cut stays away from syllables.
                left = keep_gap_ms // 2
                cuts.append(
                    {
                        "kind": "gap",
                        "start_ms": previous + left,
                        "end_ms": start - (keep_gap_ms - left),
                    }
                )
        if index in skip:
            cuts.append({"kind": "cue", "start_ms": start, "end_ms": end})
    return cuts


def rough_cut(entries, skip, media, audio, min_gap_ms=None, keep_gap_ms=300):
    """Keep original speed, intro and tail. Pause shortening is opt-in."""
    cuts = planned_cuts(entries, skip, min_gap_ms, keep_gap_ms)
    return apply_cuts(entries, skip, media, audio, cuts)


def apply_cuts(entries, skip, media, audio, cuts):
    if entries[-1][1] > media["duration_ms"] + 1:
        raise ValueError("Subtitle extends beyond the source")
    scenes, captions, suggestions = [], [], []
    cursor = removed = 0
    next_cut = iter(cuts)
    cut = next(next_cut, None)
    for index, (start, end, text) in enumerate(entries, 1):
        if text.casefold().strip(" .,!?:;。，！？…") in FILLERS:
            suggestions.append(index)
        while cut and cut["end_ms"] <= end:
            if cursor < cut["start_ms"]:
                scenes.append((cursor, cut["start_ms"]))
            cursor = cut["end_ms"]
            removed += cursor - cut["start_ms"]
            cut = next(next_cut, None)
        if index not in skip:
            captions.append(
                {"start_ms": start - removed, "end_ms": end - removed, "text": text}
            )
    tail = max(entries[-1][1], math.floor(media["duration_ms"]))
    if cursor < tail:
        scenes.append((cursor, tail))
    clips = [
        {
            "kind": "clip",
            "source": "main",
            "start_ms": a,
            "end_ms": b,
            "audio_gain": int(audio),
            "fit_mode": "contain",
        }
        for a, b in scenes
    ]
    return clips, captions, suggestions


def slices(plan, seconds):
    """Use integral seconds for exact millisecond boundaries at all integer rates."""
    if seconds < 1:
        raise ValueError("Slice length must be positive")
    frames, fps = plan["story_frames"], plan["fps"]
    for first in range(0, frames, fps * seconds):
        last = min(first + fps * seconds, frames)
        yield {
            "start_frame": first,
            "end_frame": last,
            "start_ms": first * 1000 // fps,
            "end_ms": min(
                math.ceil(plan["duration_ms"]), (last * 1000 + fps - 1) // fps
            ),
        }


def cli(binary, *args):
    return json.loads(subprocess.check_output([binary, *args, "--json"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--stagecut", default=os.environ.get("STAGECUT_BIN", "stagecut")
    )
    modes = parser.add_subparsers(dest="mode", required=True)
    cmd = modes.add_parser("transcript")
    cmd.add_argument("video", type=Path)
    cmd.add_argument("srt", type=Path)
    cmd.add_argument("--omit", type=int, nargs="+", default=[])
    cmd.add_argument(
        "--min-gap-ms",
        type=int,
        help="Shorten internal subtitle gaps at least this long",
    )
    cmd.add_argument(
        "--keep-gap-ms",
        type=int,
        help="Total pause to leave across each cut (default 300)",
    )
    destination = cmd.add_mutually_exclusive_group(required=True)
    destination.add_argument("-o", "--output", type=Path)
    destination.add_argument(
        "--dry-run", action="store_true", help="List source cuts without writing files"
    )
    cmd = modes.add_parser("slices")
    cmd.add_argument("screenplay", type=Path)
    cmd.add_argument("--seconds", type=int, default=10)
    args = parser.parse_args()
    if args.mode == "slices":
        plan = cli(args.stagecut, "validate", args.screenplay)
        print(json.dumps(list(slices(plan, args.seconds))))
        return
    if args.output and (args.output.suffix.lower() != ".json" or args.output.exists()):
        parser.error("Choose a fresh .json output")
    if args.keep_gap_ms is not None and args.min_gap_ms is None:
        parser.error("--keep-gap-ms requires --min-gap-ms")
    keep = args.keep_gap_ms if args.keep_gap_ms is not None else 300
    media = cli(args.stagecut, "inspect", args.video)
    try:
        items = cues(args.srt.read_text(encoding="utf-8-sig"))
        skip = set(args.omit)
        cuts = planned_cuts(items, skip, args.min_gap_ms, keep)
        scenes, captions, suggestions = apply_cuts(
            items, skip, media, media["audio_streams"] > 0, cuts
        )
    except ValueError as exc:
        parser.error(str(exc))
    summary = {
        "candidates": suggestions,
        "omitted": sorted(skip),
        "cuts": cuts,
        "saved_ms": sum(c["end_ms"] - c["start_ms"] for c in cuts),
    }
    if args.dry_run:
        print(json.dumps(summary))
        return
    video = args.video.resolve()
    try:
        source = os.path.relpath(video, args.output.parent.resolve())
    except ValueError:
        source = str(video)
    doc = {
        "version": 1,
        "edit": {
            "sources": {"main": {"path": source}},
            "scenes": scenes,
            "captions": captions,
        },
        "render": {"fps": max(1, min(240, round(media["fps"] or 30))), "fit": True},
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
        # Validate against the actual destination directory before publishing.
        staged = Path(tmp) / "rough.json"
        doc["edit"]["sources"]["main"]["path"] = str(video)
        staged.write_text(json.dumps(doc), encoding="utf8")
        report = cli(args.stagecut, "validate", staged)
        doc["edit"]["sources"]["main"]["path"] = source
        staged.write_text(
            json.dumps(doc, indent=2, ensure_ascii=False), encoding="utf8"
        )
        os.link(staged, args.output)
    print(
        json.dumps(
            dict(summary, frames=report["story_frames"], output=str(args.output))
        )
    )


if __name__ == "__main__":
    main()
