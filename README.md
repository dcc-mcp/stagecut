# StageCut

<p align="center">
  <img src="assets/icon.svg" alt="StageCut icon" width="72" height="72" />
</p>

**StageCut** (`stagecut`) is an agent-first, cross-platform Rust CLI and multi-platform Agent Plugin for recording desktop, browser, CLI, and **DCC-MCP** workflows, editing multi-clip camera vlogs and stylized reels, and rendering declarative JSON screenplays or **OpenTimelineIO (`.otiod`)** projects into verified **BT.709 H.264 MP4** videos, **VP9 WebM** PR demos, seamless **GIFs**, and annotated **PNG** screenshots.

## Automatic camera moves · 15 seconds

[![Original wind animation on the left. StageCut zooms into the gauge, pans to the tree crown and magnifies the changing value on the right.](assets/showcase/auto-camera.webp)](assets/showcase/auto-camera.mp4)

[Watch the 1080p video](assets/showcase/auto-camera.mp4) · [Reproduce the edit](examples/auto-camera/README.md) · [Direct your own recording](plugins/stagecut/skills/stagecut/references/recording-director.md)

Watch the wind rise from 18% to 82%. The left side plays the original animation.
On the right, StageCut follows two timed targets from the gauge to the crown.
As the wind drops, a detail lens keeps the value readable with the full tree in view.

## Make a product film with an agent

[![StageCut for Codex and Claude Code, featuring layered screen recordings](assets/showcase/stagecut-launch.jpg)](https://youtu.be/X8R_PXV1XpI)

[Watch the 60-second 4K demo on YouTube](https://youtu.be/X8R_PXV1XpI) · [Recreate the film](examples/product-reel/README.md) · [Use a template](templates/README.md)

Read the [architecture and deployment boundaries](docs/editing-architecture.md). Try the [60-second bilingual project](examples/product-reel/README.md), a [two-input starter template](templates/launch-cut.json) or the [delivery guide](plugins/stagecut/skills/stagecut/references/delivery.md). Build this checkout to use the new commands. Older marketplace releases may have a different feature set.

> $stagecut Cut a one-minute YouTube launch from these screen recordings. Open on the timeline, repeat a shot with a spotlight, label the active control, and compare the same landscape with and without my LUT. Make a separate vertical teaser in English and Chinese.

~~~sh
stagecut delivery --json
stagecut delivery youtube --source-fps 60 --style launch --json
stagecut delivery youtube-live --source-fps 60 --uplink-mbps 16 --json
stagecut template templates/launch-cut.json --json
stagecut template templates/launch-cut.json --input hero=assets/showcase/voxy-rig-capability-demo.mp4 --input detail=assets/showcase/voxy-blender-capability-demo.mp4 -o trial.json
stagecut validate trial.json --json
stagecut render trial.json -o trial.mp4
~~~

- **Edit** with 21 transitions, numbered callouts, live insets, spotlights, protected gray masks, and timed RGB 3D LUTs with a comparison wipe. Scene overlays use output pixels. Source-driven camera moves and tracked controls use recording pixels.
- **Direct recordings** with [automatic framing, detail lenses and synchronized comparisons](plugins/stagecut/skills/stagecut/references/recording-director.md). Use a StageCut capture report, verified DCC-CUA segments, an external track or optional local visual analysis. Inspect the proposed shots before writing the edit.
- **Edit by transcript** with the [optional SRT helper](plugins/stagecut/skills/stagecut/scripts/rough_cut.py). Review filler candidates, omit explicit cue numbers, retime captions and plan preview ranges without installing a speech model.
- **Reuse** a local template or inspect one at a direct HTTPS URL. Supply a trusted SHA-256 and explicit file bindings to save a remote template as a screenplay. Templates cannot run scripts.
- **Deliver** platform-specific cuts. The live option produces settings for an external encoder. The optional file helper measures loudness and true peak after AAC encoding. It does not upload.
- **Render** offline at UHD60 or opt into an external NVIDIA encoder with `--nvenc-ffmpeg /path/to/ffmpeg`. Use compatible hardware for UHD120/130 and verify playback on the target device. Requested output fps and real-time throughput are separate. StageCut outputs 8-bit SDR video.
- **Hand off** rendered cuts to editors with the optional [OTIO, XML and EDL exporter](scripts/editor_handoff.py). See the project notes for baked effects and source conform limitations.

## Real-Web DOM Annotation & Chinese Translation · 33 seconds (StageCut × GuideKit Web SDK)

[![StageCut x GuideKit live 2K DOM annotation and Chinese translation on dcc-mcp GitHub homepage](assets/showcase/guidekit-web-github-annotation-thumb.png)](assets/showcase/guidekit-web-github-annotation.mp4)

[Watch the 2K MP4 (2560×1440, 30 fps, 33 s)](assets/showcase/guidekit-web-github-annotation.mp4) · [GitHub Release 2K Asset](https://github.com/dcc-mcp/stagecut/releases/download/v0.14.0/stagecut-guidekit-web-annotation-2k.mp4) · [Web Annotation Walkthrough Guide](plugins/stagecut/skills/stagecut/references/web-annotation-walkthrough.md)

Captured live on [`https://github.com/dcc-mcp`](https://github.com/dcc-mcp) with StageCut's bundled **`@guidekit/sdk`** + [`scripts/web_annotate.mjs`](plugins/stagecut/skills/stagecut/scripts/web_annotate.mjs): exact `Range.getClientRects()` hand-drawn underlines, non-darkening 30° chisel highlighter, outward-only DOM marquee & lasso selections (zero icon slicing), collision-free Chinese margin translation notes, and clickable `×` status pill dismissal — directed with `stagecut auto-camera --focus-track` and rendered 1:1 unscaled at 2K (`2560×1440`, `dusk` Studio Backdrop).

~~~sh
stagecut guidekit web-sdk --out ./guidekit-web --json
node ./guidekit-web/web_annotate.mjs web-plan.json -o raw_2k.mp4 --focus-track focus.json --screenplay screenplay.json --json
stagecut auto-camera screenplay.json --focus-track focus.json --spotlight -o directed.json --json
stagecut render directed.json -o final_2k.mp4 --json
~~~

## Browser tutorial · 18 seconds

[![StageCut spotlights a DCC-MCP search result and marks the matching word](assets/showcase/browser-tutorial-thumb.png)](assets/showcase/browser-tutorial.mp4)

[Watch the MP4](assets/showcase/browser-tutorial.mp4) · [Plan shots from screenshots](plugins/stagecut/skills/stagecut/references/storyboards.md) · [Configure input feedback](plugins/stagecut/skills/stagecut/references/screenplay-contract.md#hand-cursor-and-shortcut-display)

Watch a search suggestion open, a pointing hand double-click the query and Ctrl+F move between Blender and Maya. A soft spotlight keeps the result readable while a yellow marker picks out the matching word. The final shot shows W, S and D as separate keys.

StageCut assembled verified Chrome window frames captured through DCC-CUA. Timing and pointer movement were edited for the walkthrough. Windows OCR located the four keyword highlights.

## Tool Capability Showcase — Produced with StageCut

All three showcase videos below were **recorded, annotated, and rendered end-to-end with StageCut (`stagecut`)** on a real cross-DCC character production pipeline (Maya · Blender 5.1 · Houdini 22):

| Maya 8-Chapter Part-by-Part Rig | Blender 5.1 Rigify 6-Chapter | Houdini 22 KineFX + Vellum GUI (PiP) |
| :---: | :---: | :---: |
| [![Voxy Maya Rig Showcase](assets/showcase/voxy-rig-capability-demo-thumb.png)](assets/showcase/voxy-rig-capability-demo.mp4) | [![Voxy Blender Rigify Showcase](assets/showcase/voxy-blender-capability-demo-thumb.png)](assets/showcase/voxy-blender-capability-demo.mp4) | [![Voxy Houdini 22 KineFX & Vellum Showcase](assets/showcase/voxy-houdini22-capability-demo-thumb.png)](assets/showcase/voxy-houdini22-capability-demo.mp4) |
| [**▶ Watch Maya Rig MP4 (30 fps, 24 s)**](assets/showcase/voxy-rig-capability-demo.mp4) | [**▶ Watch Blender Rigify MP4 (30 fps, 11 s)**](assets/showcase/voxy-blender-capability-demo.mp4) | [**▶ Watch Houdini 22 GUI MP4 (30 fps, 6 s)**](assets/showcase/voxy-houdini22-capability-demo.mp4) |

Pipeline & StageCut features demonstrated:

1. **Modeling (`dcc-mcp-blender` + `dcc-mcp/artwork`)**: **Voxy Classic** and **Voxy Fold** were modeled in Blender 5.1 using `dcc-mcp-blender` from [`dcc-mcp/artwork`](https://github.com/dcc-mcp/artwork) and exported as clean rig-free meshes (`Y=0` / `Z=0`, zero history).
2. **Cross-DCC 5-Stage Rigging & Vellum Cloth (`dcc-mcp-maya`, Blender Rigify, Houdini 22 KineFX + Vellum)**: Rigged in Maya 2022 (`dcc-mcp-maya` 5-stage pipeline with zero `nonLinear` deformers, 6 Display Layers, and 5 Selection Sets), Blender 5.1 (`rigify_generate()` modular metarig with 52 control bones and 11 zero-retargeting `DEF-*` deform bones), and Houdini 22.0 (`kinefx::jointcapturebiharmonic` + rigid limb weights + facial blink/wave expressions + `5.2 mm` uniform-remesh Vellum Cloth cape with proxy collider).
3. **Finishing with StageCut (`stagecut`)**: Rendered at **30 fps** (default) with **broadcast-standard balanced multi-line auto-wrapping captions** (84% title-safe width, CJK/English word-aware, adaptive font-size stepping), **smooth zoom-to-center + linked live Picture-in-Picture insets (`edit.insets`)** so viewers see both focused parameter/node changes and live 3D viewport reactions simultaneously, opt-in non-overlapping top segmented chapter header strip (`edit.chapters`), auto-clamped labeled highlights, opaque frosted privacy masks (`redaction_style: "frosted"`), and optional corner logo/text watermarks (`edit.watermark`).

<details>
<summary><strong>Prompt used to generate this showcase video</strong></summary>

```text
Using dcc-mcp-blender, model the two official DCC Buddy lead characters (Voxy Classic and Voxy Fold)
from dcc-mcp/artwork, publish clean rig-free Maya .ma models (Y=0, +Z forward, frozen transforms,
zero history), and rig both in Maya using dcc-mcp-maya following the canonical 5-stage production
order (Archetype -> Model Gate -> Full Skeleton -> Skin + Joint-Only Deformation Test -> Controls
with zero nonLinear deformers, 6 Display Layers, and 5 Selection Sets).

Then record and render a part-by-part rig capability showcase with StageCut:
1. Yield to Maya's idle loop between steps so the Outliner, Channel Box values, and 6 colored
   Display Layers genuinely repaint (never fabricate clicks over empty panels).
2. Isolate and demonstrate each controllable part in order: Global Master (turntable + scale),
   Root/COG (planted feet), Spine + SquashStretch/Bend, Paws + FollowBody space switch,
   Feet Roll/Bank, Eye Aim + front-of-chain facial blendShapes, Crown/Fold-Tab + FK cloth chain
   + Display Layers, and close with physics-baked action clips.
3. Render as 1280x720 30 fps H.264 MP4 with StageCut's non-overlapping top segmented chapter bar,
   labeled highlights aligned to live Channel Box rows, an opaque frosted panel over the
   account toolbar, 0.5 s opening/closing fades, and visually inspect review frames before export.
```

</details>

### Pure Computer-Use Architectural Modeling Showcase (Antigravity + Gemini Neon Extra High + DCC-CUA + StageCut)

Recorded inside **Google Antigravity** with **Gemini Neon (Extra High)** invoking **[DCC-CUA](https://github.com/dcc-mcp/dcc-cua)** + **StageCut** (`stagecut`) on a live **Blender 5.1.1** window: **100% pure Computer Use** (zero `bpy` scripts, zero `dcc-mcp-blender` plugin calls) constructing **126 beveled curved Edit-Mode architectural meshes** (`157,330` vertices / `311,964` triangles, `0` errors) followed by 360° orbit and wireframe topology verification — framed and rendered by StageCut with a `dusk` Studio Backdrop, smooth camera pan/zoom, restrained spotlights, and adaptive captions:

| Pure Computer-Use Modeling & 360° Check (Animated Preview) | StageCut Dusk Backdrop Frame & Multi-Angle Reference Check |
| :---: | :---: |
| [![Pure Computer-Use Blender 5.1.1 architecture demo rendered with StageCut](assets/showcase/blender-architecture-pure-cua.gif)](assets/showcase/blender-architecture-pure-cua.mp4) | [![360-degree Blender viewport detail verification against reference](assets/showcase/blender-architecture-pure-cua-360.webp)](assets/showcase/blender-architecture-pure-cua-360.webp) |
| [**▶ Watch Full StageCut MP4 (720p, 43 s)**](assets/showcase/blender-architecture-pure-cua.mp4) | Studio Backdrop (`dusk`) · camera pan/zoom · restrained spotlights · [DCC-CUA](https://github.com/dcc-mcp/dcc-cua) · [DCC Buddy for Blender](https://github.com/dcc-mcp/dcc-mcp-blender) · [PNG thumbnail](assets/showcase/blender-architecture-pure-cua-thumb.png) |

## Supported Features & Capabilities

StageCut combines deterministic software/DCC demo recording with non-linear editing, 3D LUT color science, stylized shaders, and audio-first explainer composition in a single Rust binary:

| Domain | Supported Capabilities | Primary Commands / Fields |
| --- | --- | --- |
| **Editable Non-Linear Projects (OTIO) & Slice Renders** | Pure-Rust **OpenTimelineIO v0.17+ (`.otiod`)** multi-track bundles (`V1` video, `V2` motion cards, `V3` captions, `FX1` color/stylize/backdrop, `A1` audio), bidirectional `Screenplay ↔ Timeline` conversion, atomic `EditCommand` batch mutations, immutable `.stagecut_history.jsonl` undo snapshots, fast partial/dirty-range preview rendering (`--start-ms/--end-ms`, `project render --dirty-only`), and parameterized `TemplateSpec` instantiation. | `stagecut project init \| validate \| inspect \| apply-ops \| undo \| export-screenplay \| render --dirty-only`, `stagecut template instantiate` |
| **Pure-Rust `.cube` 3D LUTs & Color Science** | Standard Iridas `.cube` 3D LUT parser/writer (up to 65³) with OCIO/Resolve-grade **6-tetrahedra interpolation**, ASC CDL (`slope`/`offset`/`power`/`saturation`), `lut_intensity`, warm Kodak 5219-style **halation**, vignette, organic 35mm grain, and calibrated built-in presets (`mobile_bright_film`, `natural_cinema`, `alpine_kodak_2383`, `golden_amber`, `valorant_graphic`, `cinematic_teal_orange`, `fuji_film`, `warm_sunset`, `vivid_pop`, `moody_dark`, `bw_film`). | `stagecut lut list \| generate`, `edit.color.{preset, lut_path, lut_intensity, halation}` |
| **Stylized Painterly & Comic Shaders** | Rayon-parallel pure-Rust frame shaders: **4-sector Kuwahara painterly brushwork**, soft cel-shading steps, **3×3 Sobel obsidian ink outlines**, **45° graphic halftone dots**, and radial chromatic aberration — with curated presets (`valorant_graphic`, `arcane_painterly`, `graphic_ink`) and fine-grained overrides. | `edit.stylize`, `scene.stylize` |
| **CapCut-Style & Cinema Transitions** | 11 native frame-accurate transitions: `crossfade`, `dip_to_black`, `slide_left/right/up/down`, `whip_pan`, `zoom_through`, **`film_burn_leak`** (35mm golden light-leak dissolve), **`rgb_glitch`** (chromatic slice cut), and **`diagonal_slash`** (glowing 22° angular wipe). | `transition_in`, `edit.clip_transitions` |
| **Platform Delivery Presets & Mobile BT.709** | Explicit Rec.709 `1-1-1` (`color_primaries=1`, `color_trc=1`, `colorspace=1`, `color_range=1` TV) MP4 tagging and high-clarity offline H.264 bitrate scaling. Built-in presets: `wechat` / `wecom` (1080p, `--look auto` optionally applies `mobile_bright_film` LUT for bright mobile playback; `--look none` opts out), `douyin` / `tiktok` / `shorts` / `xiaohongshu` (9:16 1080×1920), `youtube` (1080p), `bilibili4k` (4K), `square` (1080×1080), and `pr` (720p, no LUT by default). | `render.preset`, `stagecut vlog-assemble --preset wecom --look auto` |
| **Desktop, Browser, CLI & DCC Capture** | Background Windows Graphics Capture (`--window`), GDI monitor capture, Linux X11, macOS CoreGraphics, CDP browser capture (`capture.mjs`), native VT100 CLI recording (`record-cli` → asciinema `.cast`), DCC-CUA integration (`ensure-cua`), and standalone zero-FFmpeg screenshot annotation (`annotate`). | `stagecut record`, `screenshot`, `record-cli`, `encode-capture`, `annotate`, `ensure-cua` |
| **Multi-Scene Storytelling, Diagrams & Vibe Motion** | Multi-clip video/image timelines with `Cover`/`Contain`/`BlurFill` reframing, Ken Burns motion, speed ramps, Before/After `wipe_slider` & `side_by_side` comparisons, motion cards (`TitleCard`, `OutroCard`, `LowerThird`, `VlogStamp`, `CodeCard`, `DiffCard`), pure-Rust animated explainer diagrams (`flow`, `sequence`, `orbit`, `stats`, `timeline`), 2.5D tilt, linked live PiP insets (`edit.insets`), and Vibe Motion overlays. | `edit.scenes`, `edit.cards`, `edit.insets`, `stagecut preset list` |
| **Audio-First Narration, Beat Sync & SFX** | Automated TTS narration (`narrate` via Edge TTS / System TTS / Piper) with automatic scene-duration pacing and multilingual `.srt` sidecars, BGM tempo/beat detection (`detect-beats`), smooth `-14 dB` voiceover sidechain ducking, and procedural click/keystroke/transition SFX. | `stagecut narrate`, `detect-beats`, `edit.sound` |
| **AI Director QA, Reference Study & Motion Library** | Post-render encoded video & audio audit (`audit`: temporal cadence/stutter detector, >3.5s dead-frame & flash-frame detector, ITU-R BS.1770-4 / EBU R128 integrated LUFS & clipping meter), reference video deconstructor (`analyze-ref`: shot cuts, hook pacing, dominant palette, beat-cut alignment, `--out-template`), high-res micro-burst seam strips (`review-strip --blind`), encoded-video 3×3 contact sheets (`review-sheet video.mp4 --blind`), composable user/project motion component library (`library list \| show \| save \| delete`), self-describing `EffectManifest` registry, and heuristic screenplay linter (`lint`). | `stagecut audit`, `analyze-ref`, `review-strip`, `review-sheet`, `library`, `template`, `registry`, `lint`, `auto-camera`, `storyboard` |

See the [Editable Project & Extensible Plugin Architecture](docs/architecture-editable-project-and-plugins.md) for the `.otiod` schema, `EditCommand` contract, and ecosystem plugin roadmap.

### Quickstart: Non-Linear `.otiod` Projects, 3D LUTs & Mobile Vlogs

```bash
# 1. Inspect available effect manifests, LUTs, and coordinated director presets
stagecut registry --json
stagecut lut list --json
stagecut preset list --json

# 2. Generate a standard 33x33x33 Iridas .cube 3D LUT calibrated for mobile / WeChat / WeCom
stagecut lut generate --preset mobile_bright_film -o ./mobile_bright.cube --json

# 3. Assemble a beat-synced WeCom / WeChat 1080p vlog (optional mobile LUT on via --look auto; pass --look none to opt out)
stagecut vlog-assemble --input-dir ./clips --bgm ./bgm.mp3 --preset wecom --look auto -o ./vlog.json --json

# 4. Convert into an editable OpenTimelineIO (.otiod) project for iterative non-linear edits + undo
stagecut project init ./vlog.otiod --from-screenplay ./vlog.json --json
stagecut project apply-ops ./vlog.otiod ./ops.json --json
stagecut project validate ./vlog.otiod --json
stagecut project export-screenplay ./vlog.otiod -o ./vlog-v2.json --json
stagecut project undo ./vlog.otiod --json

# 5. Fast dirty-range preview, full render, and post-render cadence/LUFS audit + blind review
stagecut project render ./vlog.otiod -o ./dirty-preview.mp4 --dirty-only --json
stagecut lint ./vlog-v2.json --json
stagecut render ./vlog-v2.json -o ./vlog-final.mp4 --json
stagecut audit ./vlog-final.mp4 --json
stagecut review-sheet ./vlog-final.mp4 -o ./review-blind.png --blind --json
stagecut review-strip ./vlog-final.mp4 --at-ms 1500 --count 6 --step-ms 67 -o ./seam.png --blind --json

# 6. Study a local, URL (YouTube/Bilibili/Vimeo/direct MP4), or recorded browser reference video & save/reuse templates
stagecut analyze-ref ./reference.mp4 --auto-crop-bars --out-sheet ./ref_shots.png --out-template ./ref_tpl.json --json
stagecut analyze-ref "https://www.youtube.com/watch?v=..." --start-ms 0 --end-ms 30000 --out-sheet ./ref_shots.png --json
stagecut library list --json
stagecut template instantiate tpl_styleframe_dcc_reveal -o ./reveal.otiod \
  --var styleframe_image=./concept.png --var dcc_viewport_clip=./blender.mp4 --var final_render_clip=./final.mp4 --json
```

## Highlights

- **Declarative JSON Screenplays (`stagecut render`, `stagecut frame`, `stagecut schema`)**:
  - Multi-clip trimming, speed ramps (`speed > 1` with fast-forward badge), cover frame selection, and optional source audio trimming.
  - Smooth pan and zoom with bicubic resampling, **linked live Picture-in-Picture insets (`edit.insets`)** mirroring a secondary live region (e.g. 3D viewport while zoomed into parameters), time-aware cursor animation with a geometric dart pointer and click rings, highlight callouts, frosted-glass or solid privacy masks, OS-aware keyboard shortcut pills, and **broadcast-standard balanced multi-line adaptive captions**.
  - Timed image and PNG-sequence graphics, recorded dialogue, Edge TTS or local Piper, and multilingual UTF-8 subtitle sidecars.
- **Native Screen / Window Capture & CDP Browser Capture (`stagecut record`, `stagecut screenshot`, `stagecut encode-capture`)**:
  - Background Windows Graphics Capture for individual windows, GDI for monitors, Linux X11 and macOS CoreGraphics.
  - Timestamped browser frame + pointer capture helper (`capture.mjs`) for crisp deterministic web & AuroraView UI walkthroughs.
- **Standalone Screenshot Annotation (`stagecut annotate`)**:
  - Highlights, privacy redactions, and bottom caption bar with embedded DejaVu Sans font — works **without** FFmpeg installed.
- **Pull Request Demo Video Automation**:
  - Reusable GitHub Actions workflow (`dcc-mcp/stagecut/.github/workflows/pr-demo-video.yml`) renders `demo.webm` + `cover.png` on PRs and posts/updates an idempotent PR preview comment.
- **DCC-MCP Showcase Ready**:
  - `stagecut ensure-cua` checks and starts the shared DCC-CUA runtime through `dccmcp`. Pair StageCut exact-window capture with DCC-MCP typed operations and scoped UI control.
- **Replaceable LGPL 2.1 FFmpeg 8.1 Runtime**:
  - Dynamically loads FFmpeg 8.1 shared libraries at runtime with 64-bit compile guards and runtime ABI major-version checks (`avutil 60`, `avcodec 62`, `avformat 62`, `avfilter 11`, `swscale 9`).

## Frame a recording and direct attention

For a recorded walkthrough, preview the camera plan and bake it to a fresh screenplay.
The adjacent StageCut JSON report preserves genuine pointer events. Use the MP4
with `--visual` for a recording without telemetry. Use `--magnifier` to enlarge
controls in place and keep the viewport visible.

~~~sh
stagecut auto-camera recording.json --dry-run --json
stagecut auto-camera recording.json --cursor-idle-ms 850 -o directed.json
stagecut auto-camera examples/desktop.json --visual --dry-run --json
stagecut import-cua take/showcase.manifest.json -o take/base.json --json
stagecut template templates/wind-comparison.json --json
~~~

The CLI defaults to `--focus-mode hybrid`. It compares the area that changed after
a click with the trigger, stopping before the next action or edit. A remote response
keeps both panes visible. Changes across disconnected rows in a tree or table
can frame a whole panel. Switching tabs within the same pane reuses the view
when the next result fits. A large page change returns to the overview.
Use `--focus-mode pointer` for an event-only pass.
Automatic framing ignores masked clicks and drag endpoints and leaves events intact.
The in-render `edit.camera_auto` planner uses events and highlights without decoding
the video a second time.

Start with **no spotlight**. Only try `--spotlight --dry-run --json` when a small
result still gets lost. Check each shot's `framing`, `target`, `result_ms` (if
detected) and `spotlight` decision. A plain click, navigation between panes or a
lens needs no extra dimming. The default allowance is one per started 15 seconds,
up to four, and may yield zero. Existing lights count toward the allowance.
`--max-spotlights N` sets a ceiling. To remove an old track in a new edit, use
`--spotlight --replace-spotlights --max-spotlights 0`. Storyboard shots
need `"spotlight": true` to request dimming.

In a scripted terminal, end a `type` step with `\n` to press Enter. Both
`\n` and `\r\n` take one keystroke and put the next output at column one.
Long commands wrap at spaces when an argument fits on the next line.
Narrow previews reflow scripts while asciinema casts retain the recorded
grid. Use a bare `\r` for in-place progress updates.

For a scripted terminal or an asciinema cast, set `"auto_redact": true` on
the scene's `terminal` object to mask common email addresses, GitHub tokens,
API key formats and user home directories. Add `"redact_patterns": ["SAMPLE-482"]`
for exact literals. Matching spans typed characters, output chunks and ANSI
color changes. It covers the title and playback, leaving source files untouched.
Automatic matching is off by default and can miss unusual formats, terminal
cursor rewrites or names containing spaces. Review the render before sharing.
For recorded video pixels, use timed `edit.redactions` rectangles.

See the [SpeedTree to Unreal walkthrough](examples/wind-study/README.md) for
per-clip framing, verified parameter labels and a matched two-video motion test.

[Try the seven-second example](examples/desktop.json) with the bundled Maya footage.
It starts with a desktop frame, spotlights the character with an ellipse,
then keeps the viewport and its controls sharp together.
The [portrait example](examples/portrait.json) uses a moving blurred backdrop for a 9:16 export.

```bash
stagecut frame examples/desktop.json --at-ms 2200 -o ./spotlight.png
stagecut render examples/desktop.json -o ./desktop.mp4
stagecut render examples/portrait.json -o ./portrait.mp4
```

- Add `"backdrop": {}` inside `edit` for a padded desktop with rounded corners and a shadow. Pick a built-in wallpaper, local image, color, gradient or blurred copy of the video.
- Use `edit.spotlights` to dim or blur the surroundings of a fixed area or the recorded cursor. Captions and pointer cues stay sharp.
- For secrets, use **frosted** or **solid_black**. The optional **blur** and **pixelate** filters retain colors and coarse shapes. Video and screenshot masks both support a style per region.

See [framing, spotlights and masks](plugins/stagecut/skills/stagecut/references/screenplay-contract.md#desktop-framing) for settings and examples.

## Turn marked screenshots into a shot list

`stagecut storyboard board.json --json` locates a box, arrow tip or keyword in each reference screenshot. Review the proposed targets, capture the actual steps and run `stagecut storyboard board.json --screenplay base.json -o tutorial.json` to add highlights, optional per-shot spotlights and camera moves. Windows OCR can also locate words directly in the recording. [Storyboard guide](plugins/stagecut/skills/stagecut/references/storyboards.md)

## Record a short-lived window

Use a fresh stderr log for each take, or read stderr as a live stream.
When piping both outputs, drain stdout and stderr concurrently until EOF.
A controller that waits for process exit before reading a full pipe can
block the writer. Keep the stderr log as it arrives, even on a timeout.

~~~sh
stagecut record --window WINDOW_ID --fps 30 --duration-ms 15000 -o dialog.mp4 --json 2>dialog.log
~~~

Wait for a complete JSON line containing `stagecut_ready`. Match its
`recorder_pid` to the process you started and its `source_id` to the window ID
before acting on the dialog. The earlier `stagecut_runtime` line only reports
the build. If the process exits without readiness, check its exit code, error
and final report before continuing. A window can close during encoder startup.
The recording can still finish in that case, with no ready signal.

With `--json`, stderr also carries `stagecut_finalization` events. The
`phase` advances through `stopping`, `draining`, `flushing`, `verifying` and `published`.
Only the last phase follows successful publication of both files. Check the
process exit code and the final report, including for a playable video.

| Exit | `capture.outcome` | Meaning |
| --- | --- | --- |
| 0 | `completed` | The duration finished or the source ended normally, and the video passed verification. |
| 1 | `partial` | A verified prefix was saved, for example after a stalled read, an unresolved gap or missing input data. |
| 130 | `interrupted` | A console control interrupted the take and a verified prefix was saved. |

Startup, encoding, verification or publication failures return a nonzero
status and may have no final report. `capture.media_verified` describes the
file. It does not establish that all requested activity was recorded.

For Windows window capture, a static image still produces polling responses.
Five seconds with no response ends the take at the last completed poll.
After the cutoff the capture and input workers share a 750 ms shutdown wait.
If the capture worker already handed off its final state, delayed native
cleanup (`capture.shutdown.worker = "teardown_timeout"`) cannot extend or
invalidate otherwise verified footage. Missing handoff (`capture_timeout`)
cannot count as a completed take. The worker wait excludes encoding and
verification time. Check `capture.shutdown.control_event` for Ctrl+C,
Ctrl+Break or console close. A console close has a limited, best-effort
save interval. A recorder started without a console relies on its capture
deadline and source lifetime.

The first verified frame starts the capture clock. `capture.timing` reports
`first_frame_unix_ms` for correlation, `startup_ms` from recorder setup to that
frame, and `encoder_init_ms` for codec setup. `first_encoded_ms`,
`last_observed_ms`, `source_ended_ms` and `elapsed_ms` are offsets from the
first frame. The video covers that elapsed time rounded up to a frame interval.
Encoder shutdown and time before the first frame are excluded.

On Windows, some apps hide the window while shutting down their WebViews.
StageCut stops capturing pixels and input at the first hide and requests WGC closure.
It checks the same HWND, process ID and thread ID every 25 ms for up to
15 seconds from that hide, including WGC teardown. If Windows denied a
synchronization handle to the original window thread at binding, the limit
stays at two seconds. StageCut never switches to a different window or screen.

Finalization requires both an invalid HWND and no remaining window owner.
Thread exit alone cannot confirm destruction. A window still hidden at the
deadline, minimization, reappearance, changed owner or uncertain identity
fails the take. `capture.timing.window_hidden_ms` marks the cutoff and
`destruction_wait_ms` reports the subsequent check. The wait adds no frames
or input events to the recording.

`capture.frames` counts output frames. `encoded_source_frames` counts samples
used, `duplicated_frames` counts holds and `dropped_frames` counts observations
that did not reach the output. `effective_capture_fps` measures samples used per
second. After the initial sample, `changed_frames` and `unchanged_frames`
distinguish pixel changes from identical samples. A static WGC window can
produce a full-length recording with zero changes.

## Wait for a hidden or minimized Windows window

When a window may briefly disappear, set `--window-restore-ms` to a budget
of 1–30000 ms per interruption. Supply its exact decimal HWND. StageCut
never shows the window, activates it or searches for a replacement.

~~~sh
stagecut record --window WINDOW_ID --window-restore-ms 5000 --fps 30 --duration-ms 15000 -o restore.mp4 --json
~~~

If the window starts hidden, the budget runs through the first verified
frame. This wait precedes video time zero. A timeout before that frame fails
without publishing a file. The option requires a top-level window, a pinned
owner thread and a lifetime watch. The recorder checks the HWND, PID, thread
and window class, and retains the original WGC item throughout the take.
With this option the JSON `stagecut_ready` event includes `source_pid` and
`source_thread_id` alongside the existing `source_id` and `recorder_pid`.
It never captures the screen as a fallback. Omit the option to keep the
strict shutdown behavior above.

During a gap, StageCut suspends input sampling and writes no video frames.
It resumes only after a visible client produces a fresh, non-blank frame.
The [WGC frame timestamp](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture#acquire-capture-frames)
must follow the visibility check. Playback may hold the last image across
the missing time. The next frame keeps its position on the original clock.
If the window closes before the next frame boundary, its final verified
return can occupy one extra frame slot to avoid backdating it into the gap.
The duration limit includes this time. Visibility changes and empty frames
do not restart the budget.

Read `capture.window_restore` in the final report or adjacent JSON. It lists
the owner PID, thread ID, budget, startup wait and `gaps`. Each gap has
`start_ms`, `end_ms`, `duration_ms`, `missing_ticks`, `reason`, `outcome` and
`included_in_video`. Times are relative to the first verified frame.
Missing ticks are absent frame slots at the requested fps and are counted
separately from dropped observations. When the budget expires, identity
becomes uncertain, the item closes or recording ends during a gap, StageCut
publishes only the verified prefix. The final wait appears in the report
outside the video. Check `capture.stop_reason` and `capture.warnings` even
when the command succeeds.

## Follow a resizing window on Windows

For a responsive tutorial, start with the widest layout and opt in to
`--follow-window-resize`. The video keeps its initial dimensions. StageCut
centers the same window on opaque padding when it shrinks and fits larger
clients without stretching. The recorder keeps the original Windows Graphics
Capture item and never fills the margins from the desktop.

~~~sh
stagecut record --window WINDOW_ID --follow-window-resize --duration-ms 15000 -o responsive.mp4 --json
~~~

The sidecar reports `capture.window_resize = "fit"`. Resize transitions can
hold the last valid frame briefly while the client and compositor catch up.
The default still rejects size changes. Pointer event coordinates require a
fixed client size, so this option cannot be combined with `--show-pointer`.

## Record and replay mouse gestures

On a Windows window recording, `--show-pointer` records left, middle, right,
back and forward button gestures. Add `--show-keys` for tutorial keyboard
controls and Ctrl/Alt/Shift modifiers. Both require a focused target. Keep
input capture off when entering private information.

~~~sh
stagecut record --window WINDOW_ID --show-pointer --show-keys --duration-ms 12000 -o take.mp4 --json
stagecut auto-camera take.json --mouse-badges --cursor-idle-ms 750 -o tutorial.json --json
~~~

Mouse badges are opt-in. For overlapping input, choose `"shortcut_style": "keycaps"`.
A middle or right drag keeps the overview. A left drag frames the sampled
path, including turns and returns. Double clicks retain the gap between
presses. The cursor follows recorded positions, with interpolated travel where
the recording has only sparse events.

Use `cursor_style: "auto"` and `shortcut_style: "keycaps"` under `edit.style` for pointing-hand presses, double-click feedback and held keys. [Input events and Windows recording](plugins/stagecut/skills/stagecut/references/screenplay-contract.md#hand-cursor-and-shortcut-display)

## Install Agent Skills & Plugins

### Offline Skills Bundle Walkthrough · 14 seconds

[![StageCut offline all-in-one skills bundle installation and verification](assets/showcase/install-offline-skills-thumb.png)](assets/showcase/install-offline-skills.mp4)

[▶ Watch the Offline Install Walkthrough (MP4)](assets/showcase/install-offline-skills.mp4)

StageCut provides **three installation paths** so teams can choose between the full DCC-MCP ecosystem, lightweight online registry installs, or **zero-network self-contained release bundles** (with prebuilt CLI + LGPL 2.1 FFmpeg 8.1 runtime included):

### Option 1 · Full DCC-MCP Skills Suite (`dcc-mcp-agent-plugins`)

Install the complete multi-DCC plugin pack (Maya, Blender, Houdini, 3ds Max, Unreal Engine, Photoshop, DCC-CUA, and StageCut) across coding agents:

| Platform | Command |
| --- | --- |
| **skills.sh** (Antigravity, Cursor, Windsurf, Gemini CLI, Copilot, OpenCode, Cline) | `npx --yes skills@1.5.22 add dcc-mcp/dcc-mcp-agent-plugins --skill '*' --copy --yes` |
| **Claude Code** | `/plugin marketplace add dcc-mcp/dcc-mcp-agent-plugins` |
| **Codex** | `codex plugin marketplace add dcc-mcp/dcc-mcp-agent-plugins` → `codex plugin add dcc-mcp-agent-plugins` |

### Option 2 · Standalone StageCut Skills (Online)

| Platform | Install Command |
| --- | --- |
| **skills.sh** (Cursor, Windsurf, Gemini CLI, Copilot, OpenCode, Cline, Roo, Kiro, Amp) | `npx --yes skills@1.5.22 add dcc-mcp/stagecut --skill '*' --copy --yes` |
| **DCC-MCP Unified Agent Plugin** | `npx --yes skills@1.5.22 add dcc-mcp/dcc-mcp-agent-plugins --skill stagecut --copy --yes` |
| **Claude Code** | `/plugin marketplace add dcc-mcp/stagecut` → `/plugin install stagecut@stagecut` |
| **Codex** | `codex plugin marketplace add dcc-mcp/stagecut` → `codex plugin add stagecut@stagecut` |
| **CodeBuddy** | `codebuddy plugin marketplace add dcc-mcp/stagecut` → `codebuddy plugin install stagecut@stagecut` |
| **SkillHub / ClawHub / OpenClaw** | Install `@loonghao/stagecut` or search `stagecut` on SkillHub |
| **npm** | `npm install @dcc-mcp/stagecut-skills` |

> **Zero-binary registry installs (SkillHub / ClawHub / Smithery)**: public Skill registries prohibit `.exe`, `.dll`, and `.cmd` inside Skill archives. Use the included pure-Python bootstrapper (`plugins/stagecut/skills/stagecut/scripts/stagecut.py`) to download the verified GitHub Release binary + LGPL 2.1 FFmpeg 8.1 runtime (`SHA256SUMS.txt`-checked) into `~/.local/stagecut` and configure `STAGECUT_FFMPEG_DIR` automatically:
>
> ```bash
> python scripts/stagecut.py --ensure-runtime --json         # Inspect readiness / print plan
> python scripts/stagecut.py --ensure-runtime --yes --json   # Download, verify SHA-256, install & doctor
> python scripts/stagecut.py doctor --json                   # Cross-platform launcher pass-through
> ```

### Option 3 · Offline / Restricted-Network Self-Contained Bundle (GitHub Releases)

For environments with restricted internet access or air-gapped workstations, download a single **`stagecut-skills-bundle-<version>-<platform>.zip`** archive from [GitHub Releases](https://github.com/dcc-mcp/stagecut/releases) (`windows-x86_64`, `linux-x86_64`, or `macos-arm64`).

Every offline bundle includes:
- All 9 canonical Agent Skills (`stagecut`, `pr-demo-video`, `dcc-demo-video`, ...)
- Multi-platform plugin manifests for **Antigravity, Codex, Claude Code, Cursor, and OpenClaw**
- Prebuilt **`stagecut` CLI + replaceable LGPL 2.1 FFmpeg 8.1 shared libraries** inside `stagecut/runtime/` + `INSTALL.md`

```bash
# Windows PowerShell — extract directly into your agent skills/plugins folder and verify offline
Expand-Archive .\stagecut-skills-bundle-<version>-windows-x86_64.zip -DestinationPath "$env:USERPROFILE\.gemini\config\plugins" -Force
.\stagecut\skills\stagecut\scripts\stagecut.cmd doctor --json

# macOS / Linux — extract and verify self-contained FFmpeg runtime offline
tar -xzf stagecut-skills-bundle-<version>-linux-x86_64.zip || unzip stagecut-skills-bundle-<version>-linux-x86_64.zip
./stagecut/skills/stagecut/scripts/stagecut.sh doctor --json
```

The bundled wrapper scripts (`stagecut.cmd` / `stagecut.sh`) automatically detect the co-located `runtime/` folder and configure `STAGECUT_FFMPEG_DIR` — zero extra downloads or `PATH` edits needed. To build an offline bundle locally from a runtime archive or folder:

```bash
python scripts/package_skills.py --runtime-dir windows-x86_64=/path/to/stagecut-runtime
```

## Included skills

- **`stagecut`**: Unified CLI & demo workflow router (setup, capture, screenplay render, screenshot annotate, PR demos, DCC-MCP showcases).
- **`pr-demo-video`**: Assess a PR, apply the saved preference, and prepare or offer reviewer evidence.
- **`dcc-demo-video`**: Pair `dccmcp` + optional `dcc-buddy` + `stagecut` for crisp DCC-MCP viewport demos and before/after comparisons.
- **`stagecut-plan-demo`**: Turn a PR diff into a short shot list or a desktop capture handoff.
- **`stagecut-capture-demo`** and **`stagecut-capture-screenshot`**: Record a walkthrough or annotate a still.
- **`stagecut-share-demo`**: Attach verified media to a GitHub PR or GitLab MR.
- **`stagecut-pr-demo-settings`** and **`stagecut-setup`**: Manage auto-capture preferences and verify runtime readiness.

See [StageCut in Codex](docs/codex.md) for plugin setup, preference modes,
headless rendering, and workflow evaluation prompts.

## Share a demo

```bash
stagecut ensure-cua --status --json            # Read-only check for a UI-driven demo
stagecut render screenplay.json --json         # Writes screenplay.mp4 alongside the JSON
stagecut render screenplay.json -o demo.webm   # VP9/Opus for an explicit PR workflow
stagecut render screenplay.json -o demo.gif    # Built-in animated GIF for loops and docs
```

Omit the screenplay’s render settings to use the 1280×720 canvas at 30 fps. StageCut centers footage on the canvas while preserving its proportions. MP4 uses H.264 yuv420p, AAC for audio, and fast-start metadata for progressive playback. Set explicit render dimensions for a vertical export. Use a camera crop or zoom to preserve legibility of dense controls. Run `stagecut ensure-cua --yes` if the shared component needs installation through DCCMCP.

Add `--narration narration.json` to render speech and language-tagged `.srt` files. Use `edit.graphics` in the screenplay to place images or transparent Remotion frames over the recording. See [narration, subtitles, and graphics](plugins/stagecut/skills/stagecut/references/narration-and-graphics.md).

For tool demos and Skill publishing tutorials, use the [recording and editing checklist](plugins/stagecut/skills/stagecut/references/tool-demo-production.md).

Choose a structure for the audience and destination with the [PR, showcase, and demo reel guide](plugins/stagecut/skills/stagecut/references/demo-formats.md).

## Update StageCut

An explicit `stagecut update check --json` also reports `outdated_skills` when the CLI matches the latest stable release. In that case `stagecut update apply` repairs only older, matching official Skill installations using checksum-verified archives. It leaves the CLI and shared libraries unchanged. Check `skills_refreshed` and `reload_required` separately from the runtime's `updated` flag. The normal cached check avoids scanning agent directories.

At recording startup the terminal shows the StageCut build and cached release
status. In JSON mode `record` emits a `stagecut_runtime` line on stderr and
keeps stdout for the final report. Look for `runtime` in `doctor` and
`record --list`, or `capture.runtime` in `record` and `encode-capture`
reports and their adjacent JSON files. The video stays clean.
`update_available` is null when checks are disabled, unknown or the platform
package is unverified. Only a newer version with a matching checksum entry
sets it to true.

Ordinary StageCut commands report a cached update notice on stderr. The initial check and periodic refresh run in the background. Query `stagecut --version` for the current version, or run `stagecut update check --json` for a fresh check (`--check` / `--apply` remain supported as compatibility aliases).

StageCut follows the `dcc-mcp-update-policy/v1` contract (`ask` by default, `auto` for same-major updates, or `off`):

```bash
stagecut update policy show --json               # Inspect persisted policy (default: ask)
stagecut update policy set auto --yes --json     # Opt into automatic same-major updates
stagecut update apply --json                     # Verify SHA256SUMS and update runtime + Skills
stagecut update apply --auto --json              # Apply only when policy=auto & same-major
```

`stagecut update apply` verifies the platform archive and Skill packages against the published SHA256 list before replacing an official archive installation. Matching older StageCut Skills across installed agent skill directories are refreshed in lockstep with the runtime (`reload_required: true` when refreshed; restart or reload the agent to pick up updated Skills). Package-manager installations should update through their installer.

Set `STAGECUT_NO_UPDATE_CHECK=1`, `DCC_MCP_DISABLE_UPDATE_CHECK=1`, `CI=1`, or `stagecut update policy set off` to disable automatic checks. Explicit update commands still work.

## Automated PR & Release Demo Videos in Any Repository

### Embed Video on Pull Requests (`pr-demo-video.yml`)

Add a workflow calling StageCut's reusable PR demo Action:

```yaml
name: PR Demo Video
on:
  pull_request:
    paths: ["demos/**/screenplay.json"]

jobs:
  pr-demo:
    uses: dcc-mcp/stagecut/.github/workflows/pr-demo-video.yml@main
    with:
      screenplay_path: demos/pr-demo/screenplay.json
      cover_at_ms: 2000
      media_branch: pr-demos
      post_comment: true
    permissions:
      contents: write
      pull-requests: write
```

### Attach & Embed Feature Demo Videos in GitHub Releases (`release-demo-video.yml`)

Automatically upload a pre-rendered demo video (or render a StageCut `screenplay.json` on the fly) as GitHub Release assets and embed the clickable cover preview right inside every Release's changelog notes:

```yaml
name: Release Demo Video
on:
  release:
    types: [published]

jobs:
  release-demo:
    uses: dcc-mcp/stagecut/.github/workflows/release-demo-video.yml@main
    with:
      video_path: docs/showcase/feature-showcase.mp4
      cover_path: docs/showcase/feature-showcase-cover.png
      asset_prefix: feature-showcase
      section_title: Feature Showcase Video
    permissions:
      contents: write
```

## Build from Source

```bash
# Build Rust CLI (zero C headers or bindgen required)
cargo build --release

# Build replaceable LGPL 2.1 FFmpeg 8.1.3 shared libraries (Linux / macOS / Windows MSYS2 CLANG64)
bash scripts/build-ffmpeg.sh ./build/ffmpeg-lgpl
export STAGECUT_FFMPEG_DIR="$PWD/build/ffmpeg-lgpl/lib"

# Verify runtime & ABI
./target/release/stagecut doctor --json
```

On Windows PowerShell with an existing FFmpeg 8.1 DLL directory:

```powershell
$env:STAGECUT_FFMPEG_DIR = "C:\path\to\ffmpeg-8.1-dlls"
.\scripts\package-runtime.ps1 -FfmpegSourceDir $env:STAGECUT_FFMPEG_DIR
```

## Verification & Tests

```bash
# Core tests (FFmpeg E2E runs automatically when STAGECUT_FFMPEG_DIR is set)
cargo test -- --nocapture

# Plugin & multi-platform skills validation
python scripts/validate_plugin.py
python scripts/package_skills.py
```

## Releases

Release Please prepares version PRs from changes merged to `main`. Merging a version PR builds and tests the platform archives, then publishes the GitHub Release and checksums. [Release workflow and recovery](docs/releasing.md)

## License & Third-Party Notices

- StageCut source code is licensed under [Apache-2.0](LICENSE).
- Agent Skill instructions (`SKILL.md`) are licensed under `MIT-0` for broad compatibility across Agent Skills registries.
- See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [sources.lock.json](sources.lock.json) for embedded DejaVu Sans font and replaceable LGPL 2.1 FFmpeg 8.1.3 dependency notices.
