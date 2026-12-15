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


def rough_cut(entries, skip, media, audio):
    """Trim only explicitly selected cue spans. Retain pauses, intro and tail."""
    if not skip <= set(range(1, len(entries) + 1)):
        raise ValueError("Unknown cue number")
    if entries[-1][1] > media["duration_ms"] + 1:
        raise ValueError("Subtitle extends beyond the source")
    if len(skip) == len(entries):
        raise ValueError("Select at least one cue to retain")
    scenes, captions, suggestions = [], [], []
    cursor = removed = 0
    for index, (start, end, text) in enumerate(entries, 1):
        if text.casefold().strip(" .,!?:;。，！？…") in FILLERS:
            suggestions.append(index)
        if index in skip:
            if cursor < start:
                scenes.append((cursor, start))
            cursor = end
            removed += end - start
        else:
            captions.append(
                dict(start_ms=start - removed, end_ms=end - removed, text=text)
            )
    tail = max(entries[-1][1], math.floor(media["duration_ms"]))
    if cursor < tail:
        scenes.append((cursor, tail))
    clips = [
        dict(
            kind="clip",
            source="main",
            start_ms=a,
            end_ms=b,
            audio_gain=int(audio),
            fit_mode="contain",
        )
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
        yield dict(
            start_frame=first,
            end_frame=last,
            start_ms=first * 1000 // fps,
            end_ms=min(math.ceil(plan["duration_ms"]), (last * 1000 + fps - 1) // fps),
        )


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
    cmd.add_argument("-o", "--output", type=Path, required=True)
    cmd = modes.add_parser("slices")
    cmd.add_argument("screenplay", type=Path)
    cmd.add_argument("--seconds", type=int, default=10)
    args = parser.parse_args()
    if args.mode == "slices":
        plan = cli(args.stagecut, "validate", args.screenplay)
        print(json.dumps(list(slices(plan, args.seconds))))
        return
    if args.output.suffix.lower() != ".json" or args.output.exists():
        parser.error("Choose a fresh .json output")
    media = cli(args.stagecut, "inspect", args.video)
    items = cues(args.srt.read_text(encoding="utf-8-sig"))
    scenes, captions, suggestions = rough_cut(
        items, set(args.omit), media, media["audio_streams"] > 0
    )
    video = args.video.resolve()
    try:
        source = os.path.relpath(video, args.output.parent.resolve())
    except ValueError:
        source = str(video)
    doc = dict(
        version=1,
        edit=dict(sources={"main": {"path": source}}, scenes=scenes, captions=captions),
        render=dict(fps=max(1, min(240, round(media["fps"] or 30))), fit=True),
    )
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
            dict(
                candidates=suggestions,
                omitted=sorted(set(args.omit)),
                frames=report["story_frames"],
                output=str(args.output),
            )
        )
    )


if __name__ == "__main__":
    main()
