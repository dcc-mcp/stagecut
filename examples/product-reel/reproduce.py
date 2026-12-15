# /// script
# requires-python = ">=3.12,<3.14"
# dependencies = ["Pillow==13.0.0","numpy==2.5.5","opencv-python-headless==5.1.0.95","moderngl==5.13.0"]
# ///
"""Build local film assets, generate slot-only templates and verify their bindings."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def run(*args):
    subprocess.run(args, check=True)


def dump(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf8")


def bind(stagecut, folder, source):
    """Make a remote-safe JSON template. Only explicit local assignments contain paths."""
    payload = json.loads(source.read_text(encoding="utf8"))
    slots = {}

    def slot(obj, key):
        original = obj[key]
        label = next((k for k, v in slots.items() if v == original), None)
        if not label:
            label = f"asset{len(slots):02d}"
            slots[label] = original
        obj[key] = "slot:" + label

    edit = payload["edit"]
    for name, recording in edit["sources"].items():
        slots[name] = recording["path"]
        recording["path"] = "slot:" + name
    for item in edit["scenes"]:
        if item["kind"] == "image":
            slot(item, "path")
    for graphic in edit["graphics"]:
        slot(graphic["source"], "path")
    for lut in edit["luts"]:
        slot(lut, "path")
    slot(edit["sound"]["bgm"], "path")
    template = folder / (source.stem + ".template.json")
    dump(template, dict(version=1, name="StageCut " + source.stem, screenplay=payload))
    dump(folder / (source.stem + ".bindings.json"), slots)
    generated = folder / (source.stem + ".rebound.json")
    digest = hashlib.sha256(template.read_bytes()).hexdigest()
    command = [stagecut, "template", template, "--sha256", digest, "-o", generated, "--json"]
    for key, value in slots.items():
        command.extend(["--input", key + "=" + value])
    run(*command)
    if json.loads(generated.read_text(encoding="utf8")) != json.loads(
        source.read_text(encoding="utf8")
    ):
        raise ValueError("Template round trip changed the screenplay")
    report = subprocess.check_output([stagecut, "validate", generated, "--json"])
    dump(folder / (source.stem + ".validation.json"), json.loads(report))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument(
        "--outdoor", type=Path, help="Optional local widescreen SDR shot of at least 6.25 s"
    )
    parser.add_argument("--stagecut", default=os.environ.get("STAGECUT_BIN", "stagecut"))
    parser.add_argument("--plates", type=Path, help="Reuse layers, wall and formats MP4 files")
    parser.add_argument("--render", choices=["en", "zh", "both"])
    parser.add_argument("--nvenc", action="store_true")
    args = parser.parse_args()
    stagecut = shutil.which(args.stagecut)
    if not stagecut:
        parser.error("Provide --stagecut with the compiled executable")
    stagecut = str(Path(stagecut).resolve())
    os.environ["STAGECUT_BIN"] = stagecut
    out = args.out.resolve()
    if out.exists() and any(out.iterdir()):
        parser.error("Use a fresh output directory")
    out.mkdir(exist_ok=True, parents=True)
    if args.plates:
        for name in ("layers.mp4", "wall.mp4", "formats.mp4"):
            shutil.copyfile(args.plates / name, out / name)
    else:
        run(sys.executable, HERE / "plates.py", out)
    encoder = []
    if args.nvenc:
        ffmpeg = shutil.which("ffmpeg")
        if not ffmpeg:
            parser.error("NVENC requires FFmpeg on PATH")
        encoder = ["--nvenc-ffmpeg", ffmpeg]
    run(stagecut, "render", HERE / "inset.json", "-o", out / "inset.mp4", *encoder, "--json")
    run(sys.executable, HERE / "build.py", out, *([args.outdoor.resolve()] if args.outdoor else []))
    run(sys.executable, HERE / "portrait.py", out)
    for name in ("film-en", "film-zh", "en-1920", "zh-1920", "zh-1440"):
        bind(stagecut, out, out / (name + ".json"))
    for lang in ("en", "zh"):
        if args.render in (lang, "both"):
            run(
                stagecut,
                "render",
                out / f"film-{lang}.json",
                "--narration",
                out / "titles.json",
                "-o",
                out / f"StageCut-{lang}-4K60.mp4",
                *encoder,
                "--json",
            )


if __name__ == "__main__":
    main()
