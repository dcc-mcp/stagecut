"""Master a finished StageCut movie for a file destination. No network or publishing."""

import argparse
import json
import math
import os
import subprocess
import tempfile
from fractions import Fraction
from pathlib import Path


def capture(*args):
    proc = subprocess.run(args, capture_output=True, encoding="utf8", errors="replace")
    if proc.returncode:
        raise RuntimeError(proc.stderr.strip() or proc.stdout.strip())
    return proc


def probe(path, count=False):
    flags = ["-count_frames"] if count else []
    result = capture(
        "ffprobe", "-v", "error", *flags, "-show_streams", "-show_format", "-of", "json", path
    )
    info = json.loads(result.stdout)
    streams = info["streams"]
    return (
        next(s for s in streams if s["codec_type"] == "video"),
        next((s for s in streams if s["codec_type"] == "audio"), None),
        float(info["format"]["duration"]),
    )


def measure(path, audio):
    filt = (
        f"loudnorm=I={audio['target_lufs']}:TP={audio['true_peak_dbtp']}:LRA=11:print_format=json"
    )
    report = capture(
        "ffmpeg",
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-i",
        path,
        "-map",
        "0:a:0",
        "-af",
        filt,
        "-f",
        "null",
        "-",
    ).stderr
    data = json.JSONDecoder().raw_decode(report[report.rindex("{") :])[0]
    return filt, data


def normalize(path, audio):
    filt, report = measure(path, audio)
    if not math.isfinite(float(report["input_i"])):
        return "anull"
    return (
        filt
        + ":linear=true:measured_I={input_i}:measured_TP={input_tp}"
        ":measured_LRA={input_lra}:measured_thresh={input_thresh}:offset={target_offset}".format(
            **report
        )
    )


def master(args):
    output = args.output.resolve()
    if output.suffix.lower() != ".mp4" or output.exists():
        raise ValueError("Choose a new .mp4 destination")
    src, track, duration = probe(args.input)
    rate = float(Fraction(src["avg_frame_rate"]))
    plan = json.loads(
        capture(
            args.stagecut,
            "delivery",
            args.platform,
            "--source-fps",
            str(rate),
            "--style",
            args.style,
            "--json",
        ).stdout
    )
    if plan["purpose"] != "file":
        raise ValueError("For live streaming use the delivery report in your live encoder")
    if src.get("color_transfer") in ("smpte2084", "arib-std-b67"):
        raise ValueError("This workflow requires an SDR master")
    render, audio = plan["render"], plan["audio"]
    w, h, fps = render["width"], render["height"], render["fps"]
    kbps = plan["video"]["kbps"]
    # Do not invent source detail. Preserve the requested aspect ratio even on smaller inputs.
    if src["width"] < w and src["height"] < h and not args.upscale:
        factor = min(src["width"] / w, src["height"] / h)
        w, h = int(w * factor / 2) * 2, int(h * factor / 2) * 2
    if args.max_mib is not None:
        if not math.isfinite(args.max_mib) or args.max_mib <= 0:
            raise ValueError("File budget must be positive")
        kbps = min(
            kbps, int(args.max_mib * 8388.608 * 0.91 / duration) - (audio["kbps"] if track else 0)
        )
        if kbps < 250:
            raise ValueError("File budget is too small for this duration")
    if fps > 60 and w * h >= 3840 * 2160 and not (args.nvenc or args.copy_video):
        raise ValueError("Use --nvenc for a high-rate UHD master")
    vf = (
        f"fps={fps},scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos,"
        f"pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=0x060b13,setsar=1,format=yuv420p"
    )
    if abs(src["width"] / src["height"] - w / h) > 0.03:
        plan["warnings"].append(
            "Letterboxed to retain UI. Recompose the screenplay for a full-frame native cut."
        )
    cmd = ["ffmpeg", "-nostdin", "-v", "error", "-n", "-i", args.input]
    video_options = ["-map", "0:v:0", "-movflags", "+faststart", "-map_metadata", "-1"]
    if args.copy_video:
        if (src["width"], src["height"], rate, src["codec_name"], src["pix_fmt"]) != (
            w,
            h,
            fps,
            "h264",
            "yuv420p",
        ):
            raise ValueError("Copy mode requires matching dimensions, frame rate and H.264 yuv420p")
        video_options += ["-c:v", "copy"]
    else:
        video_options += [
            "-vf",
            vf,
            "-g",
            str(fps * 2),
            "-c:v",
            "h264_nvenc" if args.nvenc else "libx264",
            "-preset",
            "p5" if args.nvenc else "fast",
            "-b:v",
            f"{kbps}k",
            "-maxrate",
            f"{kbps}k",
            "-bufsize",
            f"{kbps * 2}k",
        ]
    if not args.copy_video and fps > 60 and w * h >= 3840 * 2160:
        video_options += ["-level:v", "6.1"]
    audio_options = []
    output.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        staged = Path(temp) / "delivery.mp4"
        if track:
            filt = normalize(args.input, audio)
            ceiling = -3.5
            gain = 0.0
            best = None
            for attempt in range(5):
                encoded = Path(temp) / f"mix-{attempt}.m4a"
                limiter = f",aresample=48000,alimiter=limit={10 ** (ceiling / 20)}:attack=4:release=80:level=0:latency=1"
                capture(
                    "ffmpeg",
                    "-nostdin",
                    "-v",
                    "error",
                    "-n",
                    "-i",
                    args.input,
                    "-map",
                    "0:a:0",
                    "-af",
                    filt + f",volume={gain}dB" + limiter,
                    "-ac",
                    "2",
                    "-ar",
                    str(audio["sample_rate"]),
                    "-c:a",
                    "aac",
                    "-b:a",
                    f"{audio['kbps']}k",
                    encoded,
                )
                _, metrics = measure(encoded, audio)
                overshoot = float(metrics["input_tp"]) - audio["true_peak_dbtp"]
                if overshoot > 0:
                    ceiling -= overshoot + 0.35
                    continue
                difference = audio["target_lufs"] - float(metrics["input_i"])
                if best is None or abs(difference) < best[0]:
                    best = (abs(difference), encoded)
                if not math.isfinite(difference) or abs(difference) <= 0.4:
                    break
                gain += max(-2.0, min(2.0, difference))
            if best is None:
                raise ValueError("Could not meet the AAC true peak target")
            cmd += ["-i", best[1]]
            audio_options = ["-map", "1:a:0", "-c:a", "copy"]
        capture(*cmd, *video_options, *audio_options, staged)
        video, sound, seconds = probe(staged, count=True)
        if (
            video["width"],
            video["height"],
            video["codec_name"],
            Fraction(video["avg_frame_rate"]),
        ) != (w, h, "h264", fps):
            raise ValueError("Unexpected dimensions, codec or frame rate")
        if abs(seconds - duration) > 0.1 or abs(
            int(video["nb_read_frames"]) - duration * fps
        ) > max(2, fps * 0.1):
            raise ValueError("Unexpected duration or frame count")
        if args.max_mib and staged.stat().st_size > args.max_mib * 1048576:
            raise ValueError("File exceeds requested budget")
        measured = None
        if track:
            if (
                not sound
                or sound["channels"] != 2
                or sound["codec_name"] != "aac"
                or int(sound["sample_rate"]) != audio["sample_rate"]
            ):
                raise ValueError("Unexpected audio format")
            _, data = measure(staged, audio)
            measured = {"integrated_lufs": data["input_i"], "true_peak_dbtp": data["input_tp"]}
            if float(data["input_tp"]) > audio["true_peak_dbtp"]:
                raise ValueError("Encoded true peak exceeds safety margin")
            if abs(float(data["input_i"]) - audio["target_lufs"]) > 1:
                plan["warnings"].append(
                    "Integrated loudness outside 1 LU tolerance. Review silence or dynamics."
                )
        os.link(staged, output)
    return dict(
        platform=plan["platform"],
        output=str(output),
        bytes=output.stat().st_size,
        width=w,
        height=h,
        fps=fps,
        seconds=seconds,
        audio=measured,
        warnings=plan["warnings"],
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform")
    parser.add_argument("input", type=Path)
    parser.add_argument("-o", "--output", required=True, type=Path)
    parser.add_argument("--stagecut", default="stagecut")
    parser.add_argument("--style", default="launch")
    parser.add_argument("--max-mib", type=float)
    parser.add_argument("--nvenc", action="store_true")
    parser.add_argument(
        "--copy-video",
        action="store_true",
        help="Master audio only, preserve matching video and its original bitrate",
    )
    parser.add_argument("--upscale", action="store_true")
    try:
        print(json.dumps(master(parser.parse_args()), ensure_ascii=False))
    except (OSError, RuntimeError, ValueError) as error:
        parser.error(str(error))
