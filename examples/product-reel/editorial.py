"""Motion graphics generated from the actual edit and local template report."""

import wave

import numpy as np
from PIL import Image, ImageDraw


def timeline(f, text, font, mono, colors):
    black, white, blue, cyan = colors
    im = Image.new("RGB", (3840, 2160), black)
    d = ImageDraw.Draw(im)
    text(d, (220, 235), "StageCut", 120, white, font, "lm")
    text(d, (3620, 235), "3840 × 2160     /     60 FPS", 58, cyan, mono, "rm")
    text(
        d,
        (220, 590),
        "Timeline" if f.lang == "en" else "剪辑时间线",
        218,
        white,
        font if f.lang == "en" else "msyhbd.ttc",
        "lm",
    )

    def x(ms):
        return 228 + round(3380 * ms / 60000)

    for n in range(121):
        a = x(n * 500)
        d.line((a, 984, a, 940 if n % 10 == 0 else 970), fill="#7A879B", width=3)
        if n % 20 == 0:
            text(d, (a, 880), f"{n // 2:02d}s", 49, white, mono)
    cursor = 0
    for scene in f.scenes:
        if scene["kind"] == "clip":
            dur = round((scene["end_ms"] - scene["start_ms"]) / scene["speed"])
        else:
            dur = scene["duration_ms"]
        color = blue if scene["kind"] == "clip" else "#CAD4DE"
        d.rounded_rectangle((x(cursor), 1030, x(cursor + dur) - 6, 1270), radius=10, fill=color)
        if dur >= 2600:
            text(
                d,
                ((x(cursor) + x(cursor + dur)) // 2, 1148),
                scene.get("source", "TYPE").upper(),
                32,
                white if scene["kind"] == "clip" else black,
                mono,
            )
        cursor += dur
    for bar in f.graphics:
        d.rounded_rectangle(
            (x(bar["start_ms"]), 1290, x(bar["end_ms"]) - 5, 1380), radius=10, fill=cyan
        )
    for item in f.luts:
        d.rounded_rectangle(
            (x(item["start_ms"]), 1400, x(item["end_ms"]) - 6, 1490), radius=10, fill="#FEAA55"
        )
    with wave.open("bach.wav", "rb") as stream:
        samples = np.frombuffer(stream.readframes(stream.getnframes()), "<i2").astype(float)
    power = np.sqrt(np.mean(samples.reshape(480, -1) ** 2, axis=1))
    for i in range(480):
        a = x(125 * i)
        h = max(3, int(152 * power[i] / power.max()))
        d.line((a, 1710 - h, a, 1710 + h), fill=cyan, width=4)
    text(
        d,
        (220, 1970),
        f"{len(f.scenes)} SHOTS     /     3,600 FRAMES     /     120 BPM",
        55,
        white,
        mono,
        "lm",
    )
    im.save(f"{f.lang}-timeline.png")


def commands(f, text, font, mono, colors, report):
    black, white, blue, cyan = colors
    for name in ("install", "template"):
        im = Image.new("RGB", (3840, 2160), black)
        d = ImageDraw.Draw(im)
        en = f.lang == "en"
        if name == "install":
            title = "Get StageCut" if en else "安装 StageCut"
            groups = [
                (
                    "CODEX",
                    "codex plugin marketplace add dcc-mcp/stagecut",
                    "codex plugin add stagecut@stagecut",
                ),
                (
                    "CLAUDE CODE",
                    "claude plugin marketplace add dcc-mcp/stagecut",
                    "claude plugin install stagecut@stagecut",
                ),
            ]
        else:
            title = "Templates" if en else "复用剪辑模板"
            groups = [
                (
                    "LOCAL    /    HTTPS",
                    'stagecut template "$URL" --json',
                    'stagecut template "$URL" --sha256 "$SHA"',
                ),
                (
                    "LOCAL TEMPLATE    /    " + report["name"].upper(),
                    "Inputs     " + "   ".join(report["inputs"]),
                    "SHA-256    " + report["sha256"][:24] + "...",
                ),
            ]
        text(d, (325, 345), title, 200, white, font if en else "msyhbd.ttc", "lm")
        for i, (tag, a, b) in enumerate(groups):
            y = 775 + 590 * i
            text(d, (338, y), tag, 67, cyan, mono, "lm")
            text(d, (338, y + 160), a, 90, white, mono, "lm")
            text(d, (338, y + 303), b, 90, white, mono, "lm")
        im.save(f"{f.lang}-{name}.png")
