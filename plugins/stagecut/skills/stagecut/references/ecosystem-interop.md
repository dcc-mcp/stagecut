# Ecosystem Interoperability: StageCut + `media-use` + HyperFrames + Remotion

Do not force one tool to do what another specializes in. Choose native StageCut when you need real screen capture, DCC-MCP workflows, CLI telemetry, PR comparison, vlog beat cutting, or lightweight diagrams — and compose cleanly with `media-use`, `HyperFrames`, or `Remotion` whenever richer motion graphics or AI media unlock a noticeably better film.

## Decision Matrix

| Scenario | Primary Tool | Hybrid Companion | Why |
| --- | --- | --- | --- |
| Live UI, IDE, DCC viewport, Browser walkthrough | **StageCut** (`record` / `cua` / `encode-capture`) | Optional `edit.graphics` overlay | Zero-latency native compositor, exact cursor & keycap telemetry |
| CLI install, GitHub repo demo, README GIF | **StageCut** (`record-cli` + `Terminal` + `CodeCard`) | Optional `stagecut narrate` | Crisp VT100 rendering + pattern redaction + seamless looping GIF |
| PR review video / Before-After comparison | **StageCut** (real capture + optional `Compare wipe_slider` / brief `DiffCard`) | — | Single-pass 720p MP4 / VP9 WebM + 3×3 `review-sheet` |
| Travel / studio Vlog + Douyin / TikTok / Shorts | **StageCut** (`detect-beats` + `vlog-assemble`) | `media-use` (custom music / voice) | Beat-snapped cuts, `BlurFill`, `BoldPop`, 9:16 UI safe-zone linting |
| Quick Tech / Science Explainer (architecture, TCP/HTTP, orbits) | **StageCut** (`Scene::Diagram` + `stagecut narrate`) | `media-use` (MusicGen / Lyria BGM, AI B-roll, Voice Turbo) | Pure Rust Audio-First auto-pacing, 5 diagram archetypes, `.srt` export |
| Bespoke Hero Film / 3D WebGL / Kinetic Typography / Animated Maps / Complex Infographic | **HyperFrames** or **Remotion** | **StageCut** (BGM ducking, desktop/DCC footage insets, final stitch) | Full GSAP / Three.js / Lottie / React SVG freedom -> stitch MP4 clips via `edit.sources` |

## Pattern A: StageCut + `media-use` (Upgrading Audio & Visual Assets)

When creating explainers, product launches, or narrative reels:

1. **Voiceover (`--narration` / `stagecut narrate`)**:
   - Default zero-setup: write per-scene `voiceover` strings and run `stagecut narrate screenplay.json -o narration.json --out-screenplay paced.json`. StageCut auto-picks the strongest provider (**ElevenLabs** → **OpenAI TTS** → **Gemini TTS** → **Edge TTS** `zh-CN-YunyangNeural` / `zh-CN-XiaoyiNeural` → offline `SystemTts`), applies broadcast voice mastering (de-harsh EQ, loudness leveling, cosine fades, silky lookahead BGM ducking), splits captions at punctuation into sleek 1-line phrases, and auto-expands every scene to match speech!
   - When the user prefers HeyGen Voice Turbo, local Kokoro (`npx hyperframes tts`), voice cloning, or a talking-head avatar: generate the audio clips via `/media-use`, place them via `{"kind": "recorded", "path": "..."}` in `narration.json`, and pass `--narration narration.json` to `stagecut render` (BGM still ducks automatically around voice!).
2. **Custom BGM, SFX & AI Imagery**:
   - Instead of generic stock tones, resolve or generate bespoke tracks via `/media-use` (HeyGen catalog, Gemini Lyria, or MusicGen) or custom illustrations (`image-generator` / `mflux`), then reference them cleanly in `edit.sound.bgm` or `Scene::Image` (with `ken_burns`)!

## Pattern B: HyperFrames / Remotion + StageCut Hybrid Composition

Use `HyperFrames` (`/hyperframes` + `/hyperframes-animation` + `/hyperframes-creative`) or `Remotion` whenever an explainer needs bespoke GSAP motion choreography, Three.js 3D scenes, Lottie characters, complex data charts (`/hyperframes-registry`), or animated maps:

1. **Author custom motion scenes in HyperFrames / Remotion** (e.g. a 5-second animated HTTP packet journey in GSAP, or a 3D Solar System in Three.js) and render them to clean lossless/high-bitrate MP4 (`scene_intro.mp4`, `scene_diagram.mp4`), or transparent RGBA PNG frames (`edit.graphics` `png_sequence`, see [Narration and graphics](narration-and-graphics.md)).
2. **Composite with real StageCut footage in `edit.sources` + `edit.scenes`**:
   - Put rendered HyperFrames/Remotion clips into `edit.sources` alongside real Maya/Blender/Browser captures from `stagecut record`.
   - Use StageCut transitions (`whip_pan`, `zoom_through`, `crossfade`), unified `edit.captions`, and `stagecut narrate` + `--narration` so the custom HTML/3D explainer blends seamlessly with live software proof!
3. **Pure Explainer Shortcut**: If the entire video is bespoke HTML/GSAP/3D motion storytelling with zero desktop/CLI capture needed, hand off directly to `/hyperframes` (using its `@remotion` or `motion-graphics` workflows) instead of forcing raw vector primitives.
