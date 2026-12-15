"""Recompose a 24 s vertical trailer using the same sources and actual canvas coordinates."""

import json
import os
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[2]
os.chdir(Path(sys.argv[1]).resolve())
FONTS = Path(os.environ.get("WINDIR", "C:/Windows")) / "Fonts"
DARK = "#060B13"
WHITE = "#F1F3F1"
CYAN = "#16B9E6"
W = 1080


def draw_text(draw, xy, msg, size, color, anchor="lm"):
    font = "arialbd.ttf" if msg.isascii() else "msyhbd.ttc"
    while True:
        face = ImageFont.truetype(str(FONTS / font), size)
        if draw.textlength(msg, font=face) <= 888:
            break
        size -= 1
    draw.text(xy, msg, font=face, fill=color, anchor=anchor)


def build(lang, height):
    en = lang == "en"
    name = f"{lang}-{height}"
    social = "TikTok" if en else "视频号" if height == 1920 else "小红书"
    doc = json.loads(Path(f"film-{lang}.json").read_text(encoding="utf8"))
    items = []
    layers = []
    now = 0
    masks = []

    def box(x, y, w, h):
        return dict(x=x, y=y, width=w, height=h)

    def shot(
        source, ms, start, stop, center, zoom, headline, cn, meta, transition=None, grade=None
    ):
        nonlocal now
        scene = dict(
            kind="clip",
            source=source,
            start_ms=start,
            end_ms=stop,
            audio_gain=0,
            speed=(stop - start) / ms,
            fit_mode="cover",
            ken_burns=dict(
                kind="custom",
                start_zoom=zoom,
                end_zoom=zoom + 0.04,
                start_center=center,
                end_center=center,
            ),
        )
        if transition:
            scene["transition_in"] = dict(kind=transition, duration_ms=330)
        if grade:
            scene["color"] = dict(preset=grade)
        items.append(scene)
        if headline:
            h = round(height * 0.245)
            img = Image.new("RGB", (W, h), DARK)
            d = ImageDraw.Draw(img)
            draw_text(d, (75, 63), meta, 40, CYAN)
            draw_text(d, (72, 155), headline if en else cn, 80, WHITE)
            path = f"{name}-{now}-caption.png"
            img.save(path)
            layers.append(
                dict(
                    start_ms=now,
                    end_ms=now + ms,
                    rect=box(0, height - h, W, h),
                    source=dict(kind="image", path=path),
                )
            )
        now += ms

    def card(ms, lines, sub):
        nonlocal now
        img = Image.new("RGB", (W, height), DARK)
        d = ImageDraw.Draw(img)
        for i, message in enumerate(lines):
            draw_text(
                d,
                (W // 2, height * 0.47 + (i - (len(lines) - 1) / 2) * 161),
                message,
                157,
                WHITE,
                "mm",
            )
        draw_text(d, (W // 2, height * 0.47 + len(lines) * 85 + 68), sub, 53, CYAN, "mm")
        path = f"{name}-{now}-title.png"
        img.save(path)
        items.append(dict(kind="image", path=path, duration_ms=ms, fit_mode="cover"))
        now += ms

    card(1500, ["StageCut"], "CODEX    /    CLAUDE CODE")
    shot("wall", 1500, 0, 2000, (0.5, 0.5), 1, None, None, None)
    shot("blender", 2000, 2800, 4680, (0.415, 0.53), 1.03, "Source", "原始录屏", "01   /   BLENDER")
    shot(
        "blender",
        2000,
        2800,
        4680,
        (0.415, 0.53),
        1.03,
        "Spotlight",
        "聚光效果",
        "01   /   BLENDER",
    )
    shot(
        "install",
        3000,
        1340,
        3630,
        (0.715, 0.51),
        1.04,
        "Control callouts",
        "控件标注",
        "02   /   CODEX",
        "wipe_up",
    )
    # In cover mode, height determines the source-to-canvas scale.
    scale = height * 1.06 / 720

    def mapped(x, y, w, h):
        return box(
            round(W / 2 + (x - 1280 * 0.715) * scale),
            round(height / 2 + (y - 720 * 0.51) * scale),
            round(w * scale),
            round(h * scale),
        )

    mark = dict(
        start_ms=7620,
        end_ms=9950,
        rect=mapped(881, 347, 67, 36),
        step=1,
        arrow="top_left",
        label="Codex",
    )
    masks.append(
        dict(
            start_ms=7000,
            end_ms=10000,
            rect=box(0, round(height * 0.56), W, round(height * 0.055)),
            style="frosted",
        )
    )
    card(1000, ["3D LUT"], "ALPINE    /    92%")
    shot(
        "outdoor",
        5500,
        750,
        6250,
        (0.68, 0.51),
        1.01,
        "Before / After",
        "调色前后",
        "03   /   LUT WIPE",
    )
    for grade, label, cn in [
        ("bw_film", "Monochrome", "黑白胶片"),
        ("warm_sunset", "Sunset", "落日暖调"),
        ("cinematic_teal_orange", "Teal & orange", "青橙电影色"),
    ]:
        shot(
            "outdoor",
            1000,
            2450,
            3450,
            (0.69, 0.52),
            1.03,
            label,
            cn,
            "04   /   COLOR",
            grade=grade,
        )
    shot(
        "maya",
        1000,
        2440,
        3710,
        (0.5, 0.59),
        1.02,
        "Iris",
        "圆形展开",
        "05   /   TRANSITIONS",
        "iris_open",
    )
    shot(
        "blender",
        1000,
        3260,
        4580,
        (0.42, 0.53),
        1.04,
        "Wipe",
        "斜向擦除",
        "05   /   TRANSITIONS",
        "diagonal_wipe",
    )
    card(2500, ["StageCut"], "github.com/dcc-mcp/stagecut")
    assert now == 24000
    r = round(height * 0.227)
    doc["render"] = dict(width=W, height=height, fps=60, fit=True)
    doc["edit"] = dict(
        sources={
            k: v
            for k, v in doc["edit"]["sources"].items()
            if any(s.get("source") == k for s in items)
        },
        scenes=items,
        graphics=layers,
        highlights=[mark],
        redactions=masks,
        style=dict(accent=CYAN),
        spotlights=[
            dict(
                start_ms=5000,
                end_ms=7000,
                shape="ellipse",
                dim=0.77,
                feather=48,
                rect=box(W // 2 - r, height // 2 - r, 2 * r, 2 * r),
            )
        ],
        luts=[dict(path="alpine.cube", start_ms=11800, end_ms=16500, mix=0.92, wipe_ms=2700)],
        sound=dict(
            bgm=dict(path="bach.wav", loop_audio=False, gain=0.78, fade_out_ms=750),
            sfx=dict(gain=0.24),
        ),
        fade_out_ms=350,
    )
    Path(f"{name}.json").write_text(json.dumps(doc, indent=2), encoding="utf8")
    print(social, name)


for language, vertical in [("en", 1920), ("zh", 1920), ("zh", 1440)]:
    build(language, vertical)
