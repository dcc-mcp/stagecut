"""Build English and Chinese screenplays with localized typography and common footage."""

import json
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from editorial import commands, timeline
from look import snow_cube
from PIL import Image, ImageDraw, ImageFont
from score import render

ROOT = Path(__file__).resolve().parents[2]
OUT = Path(sys.argv[1]).resolve()
OUT.mkdir(exist_ok=True, parents=True)
outdoor = (
    Path(sys.argv[2]).resolve()
    if len(sys.argv) > 2
    else ROOT / "assets/showcase/voxy-rig-capability-demo.mp4"
)
stagecut = os.environ.get("STAGECUT_BIN", "stagecut")
report = json.loads(
    subprocess.check_output(
        [stagecut, "template", str(ROOT / "templates/launch-cut.json"), "--json"]
    )
)
os.chdir(OUT)
snow_cube(Path("alpine.cube"))
W, H = 3840, 2160
INK, BLUE, CYAN, PAPER = "#102544", "#215AC4", "#16B9E6", "#F1F3F1"
BLACK = "#060B13"
FONTS = Path(os.environ.get("WINDIR", "C:/Windows")) / "Fonts"
BOLD, CN, MONO = "arialbd.ttf", "msyhbd.ttc", "CascadiaMono.ttf"
SOURCES = dict(
    maya="voxy-rig-capability-demo",
    blender="voxy-blender-capability-demo",
    houdini="voxy-houdini22-capability-demo",
    browser="browser-tutorial",
    install="install-offline-skills",
)


def media_path(path):
    try:
        return Path(os.path.relpath(path, OUT)).as_posix()
    except ValueError:
        return path.resolve().as_posix()


sources = {
    k: dict(path=media_path(ROOT / "assets/showcase" / f"{v}.mp4")) for k, v in SOURCES.items()
}
sources["outdoor"] = {"path": media_path(outdoor)}
sources.update({key: dict(path=key + ".mp4") for key in ("layers", "wall", "formats", "inset")})


def text(d, pos, msg, size, color, font=BOLD, anchor="mm"):
    face = ImageFont.truetype(str(FONTS / font), size)
    box = d.textbbox(pos, msg, font=face, anchor=anchor)
    if box[2] > d._image.width or box[0] < 0 or box[1] < 0 or box[3] > d._image.height:
        raise ValueError((msg, box))
    d.text(pos, msg, font=face, fill=color, anchor=anchor)


class Film:
    def __init__(self, lang):
        self.lang = lang
        self.scenes = []
        self.graphics = []
        self.cues = []
        self.now = 0
        self.luts = []
        self.spots = []
        self.masks = []
        self.marks = []
        self.insets = []

    def add(self, item, ms, transition=None, length=230):
        if transition:
            item["transition_in"] = dict(kind=transition, duration_ms=length)
        self.scenes.append(item)
        self.now += ms

    def shot(
        self,
        key,
        ms,
        start=0,
        end=None,
        zoom=(1, 1),
        center=(0.5, 0.5),
        transition=None,
        target=None,
    ):
        end = end or start + ms
        self.add(
            dict(
                kind="clip",
                source=key,
                start_ms=start,
                end_ms=end,
                speed=(end - start) / ms,
                audio_gain=0,
                fit_mode="cover",
                ken_burns=dict(
                    kind="custom",
                    start_zoom=zoom[0],
                    end_zoom=zoom[1],
                    start_center=center,
                    end_center=target or center,
                ),
            ),
            ms,
            transition,
        )

    def title(
        self, ms, en, zh, sub="", dark=False, size=310, accent=False, transition=None, zoom=1.06
    ):
        if ms >= 1000:
            self.cues.append(
                dict(start_ms=self.now, end_ms=self.now + ms, subtitles={"en": en, "zh-CN": zh})
            )
        message = en if self.lang == "en" else zh
        im = Image.new("RGB", (W, H), BLUE if accent else BLACK if dark else PAPER)
        d = ImageDraw.Draw(im)
        color = PAPER if dark or accent else INK
        font = CN if not message.isascii() else BOLD
        text(d, (W // 2, H // 2 - 60 if sub else H // 2), message, size, color, font)
        if sub:
            text(d, (W // 2, H // 2 + 337), sub, 84, CYAN if dark else BLUE, MONO)
        name = f"{self.lang}-{self.now}.png"
        im.save(name)
        self.add(
            dict(
                kind="image",
                path=name,
                duration_ms=ms,
                fit_mode="cover",
                ken_burns=dict(
                    kind="custom",
                    start_zoom=zoom,
                    end_zoom=1,
                    start_center=[0.5, 0.5],
                    end_center=[0.5, 0.5],
                ),
            ),
            ms,
            transition,
        )

    def label(self, start, end, en, zh, meta):
        # Cover legacy lower thirds. A single typographic baseline keeps the viewport clear.
        msg = en if self.lang == "en" else zh
        im = Image.new("RGB", (W, 408), BLACK)
        d = ImageDraw.Draw(im)
        text(d, (208, 195), msg, 112, PAPER, BOLD if msg.isascii() else CN, "lm")
        text(d, (W - 208, 201), meta, 65, CYAN, MONO, "rm")
        name = f"{self.lang}-caption-{start}.png"
        im.save(name)
        self.graphics.append(
            dict(
                start_ms=start,
                end_ms=end,
                rect=dict(x=0, y=H - im.height, width=W, height=im.height),
                source=dict(kind="image", path=name),
            )
        )
        self.cues.append(dict(start_ms=start, end_ms=end, subtitles={"en": en, "zh-CN": zh}))

    def plate(self, key, ms, transition=None):
        self.add(
            dict(
                kind="image",
                path=f"{self.lang}-{key}.png",
                duration_ms=ms,
                fit_mode="cover",
                ken_burns=dict(
                    kind="custom",
                    start_zoom=1.035,
                    end_zoom=1,
                    start_center=[0.5, 0.5],
                    end_center=[0.5, 0.5],
                ),
            ),
            ms,
            transition,
        )

    def write(self):
        edit = dict(
            luts=self.luts,
            spotlights=self.spots,
            redactions=self.masks,
            highlights=self.marks,
            insets=self.insets,
            style=dict(accent=CYAN),
            sources=sources,
            scenes=self.scenes,
            graphics=self.graphics,
            fade_out_ms=400,
            sound=dict(
                sfx=dict(gain=0.29),
                bgm=dict(path="bach.wav", gain=0.86, loop_audio=False, fade_out_ms=720),
            ),
        )
        for name, width in [("film", W), ("preview", 1280)]:
            doc = json.loads(
                json.dumps(
                    dict(
                        version=1,
                        edit=edit,
                        render=dict(width=width, height=width * 9 // 16, fps=60),
                    )
                )
            )
            for key in ("graphics", "redactions", "highlights", "insets", "spotlights"):
                for layer in doc["edit"][key]:
                    box = layer["source_rect" if key == "insets" else "rect"]
                    for k, v in box.items():
                        box[k] = round(v * width / W)
            Path(f"{name}-{self.lang}.json").write_text(json.dumps(doc, indent=2), encoding="utf8")
        Path("titles.json").write_text(
            json.dumps(dict(version=1, cues=self.cues), indent=2, ensure_ascii=False),
            encoding="utf8",
        )


def area(x, y, w, h):
    return dict(x=x * 3, y=y * 3, width=w * 3, height=h * 3)


def assemble(lang):
    f = Film(lang)
    en = lang == "en"
    colors = (BLACK, PAPER, BLUE, CYAN)
    commands(f, text, BOLD, MONO, colors, report)
    f.title(500, "StageCut", "StageCut", size=505, zoom=1.14)
    f.shot("layers", 3000)
    f.shot("maya", 500, 2850, 3550, (1.93, 1.78), (0.5, 0.56))
    f.title(1500, "StageCut for agents", "StageCut 智能剪辑", "CODEX    /    CLAUDE CODE", size=314)
    f.title(1000, "$stagecut", "$stagecut", dark=True, size=400)
    f.title(
        2000,
        "Cut a 60s product demo.",
        "剪一支 60 秒的产品演示。",
        "PROMPT    /    4K   60 FPS",
        size=265,
    )
    f.plate("timeline", 3500, "wipe_left")
    # Compare the same scrub position with and without a focus mask.
    f.shot("blender", 2000, 2800, 4800)
    f.label(12000, 14000, "Source recording", "原始录屏", "BLENDER")
    f.shot("blender", 2000, 2800, 4800)
    f.spots.append(
        dict(
            start_ms=14000,
            end_ms=16000,
            rect=area(345, 167, 391, 393),
            dim=0.75,
            feather=36,
            shape="ellipse",
            blur=4,
        )
    )
    f.label(14000, 16000, "Spotlight", "聚光效果", "BLENDER")
    f.shot("blender", 3000, 4800, 7800)
    f.marks.append(
        dict(
            start_ms=16100,
            end_ms=18900,
            rect=area(92, 75, 137, 31),
            label="Pose Mode" if en else "姿态模式",
            step=1,
            arrow="bottom_right",
        )
    )
    f.label(16000, 19000, "Label the active control", "控件标注", "CALLOUT   /   01")
    f.shot("inset", 3500, 17, 3516)
    f.label(19000, 22500, "Zoom with a live inset", "同步推镜与画中画", "PICTURE IN PICTURE")
    f.shot("install", 3000, 1420, 3650, transition="diagonal_wipe")
    f.masks.append(
        dict(start_ms=23000, end_ms=25500, rect=area(265, 407, 833, 31), style="frosted")
    )
    f.marks.append(
        dict(
            start_ms=23200,
            end_ms=25450,
            rect=area(880, 348, 69, 35),
            arrow="top_left",
            label="Codex",
            step=2,
        )
    )
    f.label(22500, 25500, "Mask a file path", "遮挡本地路径", "PRIVACY   /   FROSTED")
    f.shot("browser", 2500, 8070, 10370, (1.37, 1.18), (0.5, 0.643), target=(0.5, 0.59))
    f.cues.append(
        dict(
            start_ms=25500,
            end_ms=28000,
            subtitles={"en": "Keyboard cues · Ctrl + F", "zh-CN": "快捷键提示 · Ctrl + F"},
        )
    )
    f.title(1000, "Color", "调色", size=496, dark=True)
    f.shot("outdoor", 6000, 100, 6100, (1.09, 1.06), (0.55, 0.51))
    f.luts.append(dict(path="alpine.cube", start_ms=30300, end_ms=35000, mix=0.92, wipe_ms=2900))
    f.label(29000, 30300, "Original", "原色", "SOURCE   /   SDR")
    f.label(30300, 35000, "Alpine LUT", "雪境 LUT", "GRADED    /    92%")
    for start, preset, name, cn in [
        (35000, "bw_film", "Monochrome", "黑白胶片"),
        (36000, "warm_sunset", "Sunset", "落日暖调"),
        (37000, "cinematic_teal_orange", "Teal & orange", "青橙电影色"),
    ]:
        f.shot("outdoor", 1000, 2350, 3350)
        f.scenes[-1]["color"] = dict(preset=preset)
        f.label(start, start + 1000, name, cn, "COLOR PRESET")
    f.shot("wall", 2000, transition="barn_doors")
    f.scenes[-1]["transition_in"]["duration_ms"] = 520
    f.label(38000, 40000, "Barn doors", "对开", "TRANSITION   /   01")
    f.shot("maya", 1500, 2250, 3690, (1.31, 1.52), (0.5, 0.61), transition="iris_open")
    f.scenes[-1]["transition_in"]["duration_ms"] = 570
    f.label(40000, 41500, "Iris", "圆形展开", "TRANSITION   /   02")
    f.shot("houdini", 1500, 2350, 4020, transition="diagonal_wipe")
    f.scenes[-1]["transition_in"]["duration_ms"] = 560
    f.label(41500, 43000, "Diagonal wipe", "斜向擦除", "TRANSITION   /   03")
    f.shot("formats", 4000, transition="slide_up")
    f.label(43000, 47000, "Platform presets", "平台预设", "16:9    /    3:4    /    9:16")
    f.plate("template", 4500, "wipe_right")
    f.cues.append(
        dict(
            start_ms=47000,
            end_ms=51500,
            subtitles={
                "en": "Reuse a local or HTTPS template.",
                "zh-CN": "加载本地或 HTTPS 远程模板。",
            },
        )
    )
    f.shot("maya", 500, 18800, 19400, (2.04, 1.8), (0.5, 0.56))
    f.shot("blender", 500, 3700, 4490, (1.83, 1.85), (0.43, 0.54))
    f.shot("outdoor", 500, 4400, 5050)
    f.plate("install", 4500)
    f.cues.append(
        dict(
            start_ms=53000,
            end_ms=57500,
            subtitles={
                "en": "Install in Codex or Claude Code.",
                "zh-CN": "安装到 Codex 或 Claude Code。",
            },
        )
    )
    f.title(
        2500, "StageCut", "StageCut", "github.com/dcc-mcp/stagecut", dark=True, size=499, zoom=1.082
    )
    assert f.now == 60000, f.now
    timeline(f, text, BOLD, MONO, colors)
    f.write()


# This is generated audio. Always replace it atomically after successful synthesis.
with TemporaryDirectory(dir=OUT) as tmp:
    score = Path(tmp) / "bach.wav"
    render(score)
    score.replace("bach.wav")
for locale in ("en", "zh"):
    assemble(locale)
