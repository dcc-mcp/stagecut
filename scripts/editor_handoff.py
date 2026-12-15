# /// script
# requires-python = ">=3.10"
# dependencies = ["opentimelineio==0.18.1","otio-fcp-adapter==1.0.0","otio-fcpx-xml-adapter==1.0.0","otio-cmx3600-adapter==1.0.0"]
# ///
"""Export frame-locked cuts of a rendered movie or a source conform to desktop editors."""

import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path

import opentimelineio as otio

RT = otio.opentime.RationalTime
TR = otio.opentime.TimeRange


def run(*args):
    result = subprocess.run(args, capture_output=True, encoding="utf8", errors="replace")
    if result.returncode:
        raise ValueError(result.stderr.strip() or result.stdout.strip())
    return json.loads(result.stdout)


def span(start, frames, fps):
    return TR(RT(start, fps), RT(frames, fps))


def build(args):
    doc = json.loads(args.screenplay.read_text(encoding="utf-8-sig"))
    plan = run(args.stagecut, "validate", args.screenplay, "--json")
    fps = plan["fps"]
    total = plan["story_frames"]
    if not plan["scenes"]:
        raise ValueError("Use edit.scenes for a multi-source handoff")
    if args.output.suffix == ".edl" and fps > 30:
        raise ValueError("CMX timecode above 30 fps is ambiguous. Use OTIO or XML.")
    edit = doc["edit"]
    scenes = edit["scenes"]
    sources = {"default": doc.get("recording", {}), **edit.get("sources", {})}
    timeline = otio.schema.Timeline(name=args.screenplay.stem)
    timeline.global_start_time = RT(0, fps)
    video = otio.schema.Track(name="V1", kind=otio.schema.TrackKind.Video)
    timeline.tracks.append(video)
    master = args.master.resolve()
    probe = run("ffprobe", "-v", "error", "-show_streams", "-of", "json", master)["streams"]
    info = next(s for s in probe if s["codec_type"] == "video")
    from fractions import Fraction

    if (
        Fraction(info["avg_frame_rate"]) != fps
        or int(info["nb_frames"]) != total + 1
        or [info["width"], info["height"]] != plan["dimensions"]
    ):
        raise ValueError(
            "Master does not match screenplay dimensions, cadence or cover + story length"
        )
    master_url = master.as_uri()
    records = []
    originals = {}
    phase_is_aligned = True
    for i, (cut, scene) in enumerate(zip(plan["scenes"], scenes, strict=True)):
        start = cut["start_frame"]
        frames = cut["end_frame"] - start
        if scene["kind"] == "clip":
            duration = Fraction(scene["end_ms"] - scene["start_ms"]) / Fraction(
                str(scene.get("speed", 1))
            )
        else:
            duration = Fraction(scene.get("duration_ms") or 0)
        aligned = phase_is_aligned
        phase_is_aligned &= (
            bool(duration)
            and not scene.get("speed_ramp")
            and (duration * fps / 1000).denominator == 1
        )
        if frames == 0:
            continue
        url = master_url
        source_frame = start + 1
        available = total + 1
        # Rescale source time to project frames. Keep non-linear speed changes baked.
        if (
            args.sources
            and scene["kind"] == "clip"
            and aligned
            and scene["start_ms"] * fps % 1000 == 0
            and scene.get("speed", 1) == 1
            and not scene.get("speed_ramp")
        ):
            src = args.screenplay.parent / sources[scene["source"]]["path"]
            if src not in originals:
                originals[src] = run(
                    "ffprobe",
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=avg_frame_rate,r_frame_rate,nb_frames,start_time",
                    "-of",
                    "json",
                    src,
                )["streams"][0]
            stream = originals[src]
            count = stream.get("nb_frames", "")
            offset = scene["start_ms"] * fps // 1000
            # Preserve baked samples for mixed cadence, unknown lengths and partial cuts.
            if (
                stream.get("avg_frame_rate") == stream.get("r_frame_rate") == f"{fps}/1"
                and stream.get("start_time", "0") in ("0", "0.000000")
                and count.isdigit()
                and offset + frames <= int(count)
            ):
                url = src.resolve().as_uri()
                source_frame = offset
                available = int(count)
        ref = otio.schema.ExternalReference(target_url=url, available_range=span(0, available, fps))
        clip = otio.schema.Clip(
            name=f"{i + 1:03} {cut['source'] or cut['kind']}",
            media_reference=ref,
            source_range=span(source_frame, frames, fps),
        )
        record = dict(
            index=i,
            **cut,
            source_in_ms=scene.get("start_ms"),
            source_out_ms=scene.get("end_ms"),
            baked=url == master_url,
            source_frame=source_frame,
        )
        clip.metadata["stagecut"] = record
        records.append(record)
        video.append(clip)
    if args.output.suffix != ".edl" and any(s["codec_type"] == "audio" for s in probe):
        audio = otio.schema.Track(name="A1", kind=otio.schema.TrackKind.Audio)
        audio.append(
            otio.schema.Clip(
                name="Full mix",
                media_reference=otio.schema.ExternalReference(
                    target_url=master_url, available_range=span(0, total + 1, fps)
                ),
                source_range=span(1, total, fps),
            )
        )
        timeline.tracks.append(audio)
    return timeline, records, total, fps


def export(args):
    output = args.output.resolve()
    if output.exists() or output.suffix not in {".otio", ".xml", ".fcpxml", ".edl"}:
        raise ValueError("Choose a new .otio, .xml, .fcpxml or .edl path")
    timeline, records, total, fps = build(args)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as scratch:
        staged = Path(scratch) / output.name
        otio.adapters.write_to_file(timeline, str(staged))
        kwargs = {"rate": fps} if output.suffix == ".edl" else {}
        result = otio.adapters.read_from_file(str(staged), **kwargs)
        track = result.video_tracks()[0]
        clips = list(track.find_clips())
        if (
            len(clips) != len(records)
            or abs(result.duration().rescaled_to(fps).value - total) > 0.01
        ):
            raise ValueError("Round trip changed cut count or duration")
        for clip, record in zip(clips, records):
            if (
                abs(
                    clip.range_in_parent().start_time.rescaled_to(fps).value - record["start_frame"]
                )
                > 0.01
            ):
                raise ValueError("Round trip changed cut position")
            if (
                abs(clip.trimmed_range().start_time.rescaled_to(fps).value - record["source_frame"])
                > 0.01
            ):
                raise ValueError("Round trip changed source in point")
        os.link(staged, output)
    return dict(output=str(output), fps=fps, frames=total, cuts=records)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("screenplay", type=Path)
    parser.add_argument("master", type=Path)
    parser.add_argument("--stagecut", default="stagecut")
    parser.add_argument(
        "--sources", action="store_true", help="Use ungraded originals for normal-speed clips"
    )
    parser.add_argument("-o", "--output", type=Path, required=True)
    print(json.dumps(export(parser.parse_args())))
