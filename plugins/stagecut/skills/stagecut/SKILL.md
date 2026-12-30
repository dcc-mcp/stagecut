---
name: stagecut
description: >-
  Record desktop, browser, and DCC-MCP application walkthroughs, edit camera vlogs and stylized
  montages, and render declarative JSON screenplays or editable OpenTimelineIO (.otiod) projects
  into shareable MP4 videos, VP9 WebM PR demos, and annotated PNG screenshots with StageCut. Use
  when asked "帮我做个视频" / "剪个视频" / "make a video", creating a PR demo video, travel/friends
  vlog, stylized reel, DCC-MCP showcase (Maya, Blender, Houdini, 3ds Max, Unreal, Photoshop, Godot),
  demonstrating a tool or Skill publishing workflow, capturing browser UI flows, or annotating
  before/after screenshots with highlights, redactions, and captions.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Cross-platform Windows/macOS/Linux. Uses the independently installed StageCut CLI (stagecut) with replaceable LGPL 2.1 FFmpeg 8.1 shared libraries.
    # x-release-please-start-version
    version: "0.14.0"
    # x-release-please-end
    search-hint: "stagecut demo video PR demo pull request video DCC showcase screen recording screenplay OTIO otiod LUT 3D LUT stylize wechat wecom VP9 WebM screenshot annotate caption highlight redact before after 帮我做个视频 剪个视频 演示视频 工具演示 企微 微信 运镜 字幕 PR视频 录屏 标注 截图"
    tags: "stagecut, demo-video, pr-demo, dcc-showcase, vlog, otio, lut3d, stylize, screen-recording, screenplay, screenshot-annotation, vp9, webm, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut/SKILL.md
---

# StageCut — Demo Video, PR Walkthrough, CLI & Social Vlog Toolkit

Use StageCut (`stagecut`) to turn live desktop/browser/DCC workflows, CLI installs, PR diffs, and multi-clip travel vlogs into compact **H.264 MP4** (16:9 YouTube/chat or 9:16 Douyin/TikTok/Shorts), **VP9 WebM** PR demos, seamless looping **GIFs**, and annotated **PNG** screenshots.

## 0. Context Grounding, Guided Intake & Intent Router (Always Run First)

For product films, ask only for missing choices that change the cut. Start with destination, feature to demonstrate, style and language. Offer examples such as a 4K YouTube launch, a vertical Channels tutorial or a live encoder handoff. Use [delivery and templates](references/delivery.md) to select a cadence, mix, scene treatment, reusable template and verification steps. Run `stagecut delivery --json` and `stagecut delivery <target> --source-fps <rate> --style launch --json` when supported. Keep original preferences and avoid repeated questions. Use separate localized cuts if requested. Show actual effects on the same shot before and after, then provide replayable project files and the install command for the selected agent.


**Execution-first evidence for software, tools and PRs.** Before designing the cut, identify the exact baseline/candidate revision, build or launch the real tool in an authorized test environment, and record the operation with its independently verified outcome. For GUI/DCC changes, use the actual application window; for CLI/SDK changes, capture a real command or representative program invocation and inspect its actual output or generated artifact. A synthetic input is acceptable; synthetic execution is not. Prefer the same input, view and settings before/after. Title cards, diff snippets, diagrams, metrics and captions are brief context only, never substitutes for live evidence. If a real execution is unavailable after checking the repository's documented commands, installed tools and authorized workspace, ask the user for the specific missing launch/build command, executable, script or environment. Defer the demonstration, or label an explicitly requested explainer as illustrative; do not publish it as a PR demonstration. For docs-only changes with no observable runnable behavior, provide a review note instead of inventing a video.

1. **Read standing preferences & registry**: run `stagecut profile show --json` to inherit the user's preferred backdrop preset, accent color, language, caption theme/position, and SFX defaults. Use `stagecut registry --json` to discover built-in 3D LUTs, stylized shaders, transitions, and parameter ranges.
2. **Ground in project or media context**:
   - **Code / Repo / PR task**: inspect `README.md`, `Cargo.toml` / `pyproject.toml` / `package.json`, `git diff`, and any `icon.svg` / brand assets to extract real install commands, changed behavior, and brand accent colors.
   - **Vlog / Social short task**: inspect the media folder (`stagecut inspect` / image dimensions) and optional `--bgm` audio (`stagecut detect-beats`) before cutting.
3. **Context-Aware Guided Intake (Ask Only When Unclear)**:
   - **Skip asking and start executing immediately** when the active conversation, PR diff, repository context, or user prompt already makes the target platform, framing, and style clear (or the user says "just build it" / "按你推荐直接做").
   - **Ask ONE concise, structured intake question** when invoked in a fresh session with vague or missing context (e.g., "帮我做个视频", "剪个视频", "make a video") — bundle the missing items once instead of multi-turn interrogation:
     1. **Target platform & aspect ratio**: WeChat / WeCom (`wechat` / `wecom`, 16:9 1080p), Douyin / TikTok / Shorts / Xiaohongshu (`douyin` / `tiktok` / `shorts` / `xiaohongshu`, 9:16 1080×1920), YouTube / Bilibili (`youtube` 1080p / `bilibili4k` 4K), or GitHub PR / README (`pr` 1280×720).
     2. **Content & framing**: full-screen edge-to-edge (recommended for camera vlogs & reels) vs studio desktop backdrop frame (`edit.backdrop`, recommended for software/UI/DCC demos).
     3. **Visual look & optional mobile LUT**: natural raw colors (`--look none`), mobile-calibrated bright film (`mobile_bright_film` — optional default for `wechat`/`wecom` camera vlogs via `--look auto` to avoid dark phone playback), cinematic film (`natural_cinema`, `alpine_kodak_2383`, `golden_amber`), or stylized painterly/ink (`valorant_graphic`, `arcane_painterly`, `graphic_ink`).
     4. **Audio, captions & length**: target length (e.g., 15–30 s / 60 s), BGM / TTS narration (`stagecut narrate`), and subtitle language/style.
4. **Route user intent to the matching archetype playbook** (load only the matching file):

| User Intent / Expression | Archetype Playbook | Recommended Output |
| --- | --- | --- |
| Product reveal, launch film, feature promo ("发推/官网/宣传片") | [Product launch](references/archetypes/product-launch.md) | 16:9 1080p MP4 (+ optional 9:16 cut) |
| CLI install, SDK setup, README GIF ("安装教程/CLI/动图") | [CLI install](references/archetypes/cli-install.md) | MP4 or looping GIF (`record-cli` + `Terminal`) |
| PR/MR review evidence ("PR效果/给Reviewer看") | [PR evidence](references/archetypes/pr-evidence.md) | 1280×720 MP4 / VP9 WebM (real recorded action + verified result; `Compare` for same-input before/after) |
| Step-by-step tool or UI tutorial ("怎么操作/功能演示") | [Tool walkthrough](references/archetypes/tool-walkthrough.md) | 1280×720 MP4 (`auto-camera` + `step`/`arrow` + `insets`) |
| Before/After visual comparison ("前后对比/优化差异") | [Before/After](references/archetypes/before-after.md) | `Compare` (`wipe_slider` / `side_by_side`) or annotated PNG |
| Multi-clip travel/friends vlog ("出去玩/剪vlog/发微信/发企微") | [Vlog montage](references/archetypes/vlog-montage.md) | Full-screen `vlog-assemble --preset wechat\|wecom --look auto` + BT.709 `1-1-1` |
| Stylized graphic/painterly montage ("风格化/瓦罗兰特/漫改/特效混剪") | [Vlog montage](references/archetypes/vlog-montage.md) | `edit.stylize` (`valorant_graphic`/`arcane_painterly`) + `diagonal_slash` / `rgb_glitch` |
| Douyin, TikTok, Shorts, Xiaohongshu cut ("抖音/小红书/TikTok/Shorts") | [Social short](references/archetypes/social-short.md) | 9:16 `1080×1920` (`douyin`/`xiaohongshu`/`tiktok`/`shorts`) + `BoldPop` captions |
| Knowledge, science, or architecture explainer ("什么是太阳系/HTTP/TCP/DCC-MCP") | [Knowledge explainer](references/archetypes/knowledge-explainer.md) | **Audio-First**: AI art + Vibe Motion + `Scene::Diagram` + `stagecut narrate` + BGM |
| Live webpage / GitHub / docs annotation & bilingual margin translation ("网页标注/GitHub重点标注/中文边注翻译") | [Web annotation walkthrough](references/web-annotation-walkthrough.md) | 2K `2560×1440` 1:1 MP4 (`scripts/web_annotate.mjs` + `@guidekit/sdk` + `auto-camera --focus-track`) |
| Creative poster, AI-image Vibe Motion trailer, or HyperFrames/Remotion/`media-use` hybrid | [Vibe Motion](references/vibe-motion.md) · [Ecosystem interop](references/ecosystem-interop.md) | `vibe` effects (`float_3d`, `beat_pulse`, `kinetic_title`) + custom art |
| DCC-MCP scene edit, viewport modeling, rigging, shader showcase | [DCC showcase workflow](references/dcc-showcase-workflow.md) | `dccmcp` + scoped DCC-CUA + `stagecut record --window <HWND>` |

### Platform Delivery & Optional Mobile/WeCom LUT Standards

| Delivery Preset | Resolution | Color Tagging | Default `--look auto` (Vlogs) | Framing Default |
| --- | --- | --- | --- | --- |
| `wechat` / `wecom` | `1920×1080` | BT.709 `1-1-1` TV | `mobile_bright_film` (optional; `--look none` opts out) | Full-screen (vlogs) / Backdrop (UI demos) |
| `douyin` / `xiaohongshu` | `1080×1920` (9:16) | BT.709 `1-1-1` TV | `mobile_bright_film` | Full-screen `Cover` or `BlurFill` |
| `tiktok` / `shorts` | `1080×1920` (9:16) | BT.709 `1-1-1` TV | `natural_cinema` | Full-screen `Cover` or `BlurFill` |
| `youtube` / `bilibili4k` | `1920×1080` / `3840×2160` | BT.709 `1-1-1` TV | `natural_cinema` | Full-screen or Studio Backdrop |
| `pr` | `1280×720` | BT.709 `1-1-1` TV | `none` (pixel-accurate UI) | Studio Backdrop (`edit.backdrop`) |

## Director Brief, Editing Craft & Pacing Rules

- **Style Presets (`stagecut preset list`) & Motion Library (`stagecut library list`)**: Choose a coordinated preset (`tech_dark`, `kurzgesagt_cosmos`, `apple_clean`, `cyber_terminal`, `cinematic_vlog`, `wechat_friends_vlog`, `valorant_stylized`, `douyin_viral`, `vibe_poster`) and browse reusable camera curves, Vibe recipes, and `.otiod` templates (`stagecut library list --json`) before authoring from scratch. Save refined recipes back with `stagecut library save` so every production compounds. See [Editing Craft](references/editing-craft.md) and [Director Loop](references/director-loop.md).
- **Reference Study & Non-Linear Projects (`.otiod`)**: When given a local reference video or public YouTube/Bilibili/Vimeo/direct HTTPS link, run `stagecut analyze-ref <video_or_url> --out-sheet ref_shots.png --out-template ref_tpl.json --json` (supports `--crop x,y,w,h`, `--auto-crop-bars`, `--start-ms/--end-ms`, and optional `--cookies-from-browser` with user-installed `yt-dlp`; for authenticated/restricted browser playback, never bypass login/CAPTCHA/DRM — instead capture 15–45 s from the user's real signed-in Chrome/Edge window with `stagecut record --window <HWND>` and analyze the cropped player region). For multi-turn iteration, use `stagecut project init / validate / inspect / apply-ops / undo / export-screenplay / render --dirty-only` (pure-Rust OpenTimelineIO v0.17+) and `stagecut template instantiate <id_or_file> -o project.otiod`. Generate standard Iridas `.cube` 3D LUTs via `stagecut lut list` and `stagecut lut generate --preset <preset> -o look.cube`.
- **Director Brief, Concept Pitch & Styleframe Lock (for >15 s or creative requests)**: Before recording or assembling a multi-scene piece, propose 3–4 crisp concept pitches (or align on a beat table: **Target audience, Hook, Beat-by-beat visual & voiceover script, Audio/BGM plan, Output preset**), and lock 2–3 hero Styleframes (`stagecut frame` or ImageGen -> Blender/Maya via DCC-MCP) before full rendering (skip prompting if the user asked for a quick PR cut or said "just build it").
- **Value-First Hook & Zero Static Dead Frames**: Open on the outcome, visual question, or crisp `TitleCard` — never on blank loading spinners. Never leave any frame visually static for >3.5 s (use zoom, tilt, micro-zoom, Ken Burns, animated diagrams, or typing).
- **Audio-First Narration & Beat-First Timing**:
  - Explainers & tutorials with narration: write conversational `voiceover` per scene, run `stagecut narrate screenplay.json -o narration.json --out-screenplay paced.json` (uses neural Edge TTS / `uvx edge-tts` with offline `SystemTts` fallback) so scene durations auto-fit speech cleanly, then render with `--narration narration.json` (BGM auto-ducks `-14 dB`).
  - Music-driven vlogs / shorts: detect beats (`stagecut detect-beats`) and assemble on beat boundaries (`stagecut vlog-assemble --bgm`).
- **Pre-Flight Gap Check**: Scan before delivering — never ship an explainer without spoken voiceover unless requested silent, >12 s narrative/promo reels without ducked BGM, or complex 3D/custom motion segments without offering `/hyperframes` + `/media-use` hybrid composition.
- **Anti-Robotic Capture**: Wait for UI stabilization before acting, leave a 400–800 ms opening hold, pause 300–500 ms before clicks, sample drags smoothly (~25–35 ms), and hold 1.5–2.5 s on verified outcomes. Use [`stagecut storyboard`](references/storyboards.md) when marked screenshots or words to locate are provided.

See [Director Loop](references/director-loop.md), [Editing Craft](references/editing-craft.md), [Ecosystem Interop](references/ecosystem-interop.md), [Demo formats](references/demo-formats.md), and [Tool demo production](references/tool-demo-production.md).

## 1. Preflight & auto-bootstrap the StageCut CLI

Check whether `stagecut` is available on `PATH`, via `STAGECUT_BIN`, or through the
cross-platform Python resolver `scripts/stagecut.py` (works across Windows/macOS/Linux
including SkillHub/ClawHub/Smithery text-only installs; `scripts/stagecut.sh` /
`scripts/stagecut.cmd` remain supported for GitHub and offline bundle installs):

```bash
python scripts/stagecut.py --ensure-runtime --json
python scripts/stagecut.py --version
python scripts/stagecut.py doctor --json
```

- `stagecut doctor --json` verifies replaceable LGPL 2.1 FFmpeg 8.1 shared libraries
  (`libavutil 60`, `libavcodec 62`, `libavformat 62`, `libavfilter 11`, `libswscale 9`). MP4 needs the current StageCut FFmpeg bundle with OpenH264 and AAC.
- `stagecut annotate` works standalone without FFmpeg.
- On an explicit update request, run `stagecut update check --json`. A current CLI can still have `outdated_skills > 0`. Apply the same approval policy to Skill-only repairs, check `skills_refreshed` even when `updated` is false, and reload when `reload_required` is true. Do not infer that a registry or browser extension is missing from an older Skill's instructions.
- Read `runtime.current_version`, `latest_version` and `update_status` from `doctor --json` before capture. Include the build and update status in the handoff from `capture.runtime`, outside the video. A null `update_available` gives no update decision. Keep recording independent of updates. For older builds use `stagecut --version` and inspect `auto-camera --help`.
- Use `stagecut --version` to identify the runtime. StageCut follows `dcc-mcp-update-policy/v1` (`ask` default): a cached `stagecut_update` notice may appear on stderr while `--json` stdout stays unchanged. Run `stagecut update check --json` for a fresh check; when `auto_eligible` is `true` (`policy` is `auto` and `same_major` is `true`), run `stagecut update apply --auto` (which revalidates `auto` + same-major before installing); otherwise ask the user before invoking `stagecut update apply`. Users can opt into automatic same-major updates via `stagecut update policy set auto --yes` (or disable checks with `off` / `STAGECUT_NO_UPDATE_CHECK=1` / `DCC_MCP_DISABLE_UPDATE_CHECK=1`). Updates refresh matching StageCut Skills alongside the runtime; when `reload_required` is true, advise the user/agent to reload the StageCut Skill.
- If `python scripts/stagecut.py --ensure-runtime --json` reports `"status": "missing"`, ask user consent before bootstrapping the verified StageCut CLI + FFmpeg 8.1 runtime automatically:

```bash
# Downloads from https://github.com/dcc-mcp/stagecut/releases, verifies SHA256SUMS.txt,
# extracts safely into ~/.local/stagecut, configures STAGECUT_FFMPEG_DIR, and runs doctor --json
python scripts/stagecut.py --ensure-runtime --yes --json

# Or install offline from a manually downloaded release archive (.zip / .tar.gz):
python scripts/stagecut.py --install-archive /abs/path/stagecut-<version>-<platform>.zip --json
```

- You may also extract an all-in-one offline skills bundle (`stagecut-skills-bundle-<version>-<platform>.zip`, with co-located `runtime/`) or build locally with `cargo build --release` and `scripts/build-ffmpeg.sh`.

## 2. Capture source footage or screenshots

### Workflows that operate an application UI

Use the project-owned DCC-CUA route. Start with `stagecut ensure-cua --status --json`
and run `stagecut ensure-cua` to start the existing shared host. Use `--yes` when authorized to install or repair its component.
Use the project-owned `dccmcp cua --` runtime for external browsers. For registered
DCC hosts use scoped `dccmcp ui-control` where advertised. Respect stricter workspace routes. Report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`
for the authorized target before the first observation or input. If the route
or any binding is missing, stop UI work and report the gap. Never switch to a
generic browser or desktop controller. Record real demonstrations with
StageCut on the same target. Keep raw footage, timestamps and matching
readback separate from illustrative overlays or replay.

For a floating DCC tool, verify the owning host window for capture and the
panel for input. Report both bindings and verify post-action state.

Show a DCC Buddy pet only during an explicit, active MCP or CUA
dispatch. Ordinary conversation keeps the human portrait. A running
daemon or recording request alone never qualifies. Anchor feedback to the
bound window, suppress overlays for clean captures and clear them when the
task ends. Only matching readback earns a success cue.

See [DCC showcase workflow](references/dcc-showcase-workflow.md).

### Desktop, native app, or DCC window

```bash
stagecut record --list --json
# Record a specific window (cross-platform: Maya, Blender, Unreal, Electron, browser)
stagecut record --window WINDOW_ID --duration-ms 12000 -o /abs/path/raw.mp4 --json
# Windows window only. Use --show-pointer for sampled mouse gestures and --show-keys only for intended keyboard feedback.
stagecut record --window WINDOW_ID --show-pointer --duration-ms 12000 -o /abs/path/raw.mp4 --json
# Or capture a single clean PNG
stagecut screenshot --window WINDOW_ID -o /abs/path/raw.png --json
```

- Record silently unless audio is part of the demonstrated behavior (`--system-audio` on macOS), or mix fitting BGM/voiceover at render time via `--narration narration.json`.
- Prefer a bound window (`stagecut record --window <HWND>`) for application walkthroughs — do not rely on `dcc-cua` MCP `start_recording` (which requires `DCC_CUA_RECORDING_OUTPUT_ROOT`), and do not treat benign `1×1` `WS_EX_TOPMOST` helper windows (such as `WeMail` at `(0,0)`) as a WGC recording blocker. On Windows, `--window` uses Windows Graphics Capture directly on the target HWND client area.
- **Occluded Electron / Chromium / WebView2 windows**: backgrounded Chromium/Electron apps (e.g. WorkBuddy, VS Code, Electron clients) may suspend D3D swapchain repaints and yield an all-white/uniform sample frame when occluded. Bring the target window un-occluded to the foreground (`dcc-cua` `snapshot` with `activate_before: true`), verify a non-blank `stagecut screenshot --window <HWND>` (checking `warnings` is empty), and only then record. Reserve foreground work for controls that require physical input or compositor paint. Use separate evidence for menus hosted in a different window.

### Browser recordings and existing capture manifests

For external Chrome and Edge, run `stagecut ensure-cua --status --browser --json`.
The registry lists DCC hosts. An empty registry says nothing about browser attachment.
Use `dccmcp cua -- list --on-screen` for metadata, then keep one scoped browser task
through attachment, exact tab binding, action and readback. Report the verified binding
before observation. Prefer the authorized existing-profile browser_prepare route for a
signed-in session. Extension availability and pairing are separate. Stop on interruption.
For an embedded DCC panel, bind the owning application and its advertised UI route.
Keep observation and input on that route. If the binding fails, stop and
report the missing prerequisite.

Outside those projects and any explicit dcc-cua request, two bundled CDP helpers are available:
- `scripts/capture.mjs` for Playwright pointer + frame capture (`stagecut encode-capture`).
- `scripts/web_annotate.mjs` (backed by bundled `scripts/guidekit-sdk/` `@guidekit/sdk`, also exportable standalone via `stagecut guidekit web-sdk --out <dir>`) for real-webpage 2K DOM/text-range annotation, bilingual Chinese margin translations, human-paced scrolling, and automatic `stagecut auto-camera --focus-track` generation. See [Web annotation walkthrough](references/web-annotation-walkthrough.md).

```bash
stagecut encode-capture /abs/path/capture-dir/manifest.json -o /abs/path/raw.mp4 --json
node scripts/web_annotate.mjs web-plan.json -o raw_2k.mp4 --focus-track focus.json --screenplay screenplay.json --json
```

See [Recorders & event timing](references/recorders-and-timing.md) for coordinate normalization and FPS rules.

## 3. Compose and visually verify

For an existing capture or DCC-CUA manifest, see [Direct a recording](references/recording-director.md).
Use `import-cua` for finalized segments and `auto-camera --dry-run` before baking
camera, spotlight or magnifier cues. For wind and other small viewport changes,
compare timed regions on the raw sources and keep evidence shots at normal speed.

### Annotated screenshot

Write `annotations.json` with `highlights`, `redactions` and an optional bottom `caption`. Use opaque frosted or black masks for tokens, emails and paths. Blur and pixelation retain source information.

```bash
stagecut annotate /abs/path/raw.png /abs/path/annotations.json -o /abs/path/annotated.png --json
```

### Declarative screenplay demo video

1. Query the live schema and inspect the recorded clip:

   ```bash
   stagecut schema --json
   stagecut inspect /abs/path/raw.mp4 --json
   ```

2. Author `screenplay.json` (see [Screenplay contract](references/screenplay-contract.md)):
   - Trim idle setup with `edit.clips`. Speed up repeat waits while keeping causal state transitions visible.
   - **Frame the result.** Review `stagecut auto-camera raw.json --dry-run --json` first. Hold when the action already fits. Keep the click and the new panel readable together. Use `--focus-track` for verified regions when the estimate misses.
   - **Studio Backdrop Default (`edit.backdrop`)**: always include `edit.backdrop` (e.g. `{"source": {"kind": "desktop", "preset": "dusk"}, "padding": 36, "radius": 16, "shadow": 0.44}` — presets: `ocean`, `dusk`, `dawn`, or a matched `gradient`/`solid`/`video` backdrop) unless raw unframed footage is explicitly requested.
   - **Keep gesture evidence intact.** Use the recording's move samples, real button names, press times and double-click intervals. For input tutorials use `--mouse-badges` and set `edit.style.shortcut_style` to `keycaps` for overlapping controls. Leave badges off in presentation cuts. Identify any interpolated travel. Never infer held buttons, keys or a double click from a video alone.
   - **Leave spotlights off by default.** Zero is a valid result. Only try `--spotlight` for an isolated detail that remains hard to locate after framing. Never dim the other half of a split view, repeat an existing app highlight, blur context around a moving pointer, or fill a quota. Review `shots[].spotlight` and any `frequent_spotlights` warning. See [recording direction](references/recording-director.md).
   - **Adaptive & Bilingual Captions**: keep `edit.style.caption_position: "auto"` (chooses a stable edge for each landscape caption using the actual overlap with actions and cues, or override individual `Caption.position`: `"top"`/`"bottom"`), keep `edit.style.caption_theme: "auto"` (renders crisp frosted light-glass pills on dark UIs and dark obsidian pills on light UIs — never dark-on-dark), and keep `edit.style.caption_scale` near `1.0` (`0.6..=1.8`, automatically scaled proportionally to effective 16:9 canvas height). StageCut v0.6+ includes system CJK fallback (`Microsoft YaHei` / `PingFang SC` / `Noto Sans CJK SC`) and preserves explicit `\n` breaks in `edit.captions`, so bilingual captions can be written directly as `"中文说明\nEnglish caption"` (on legacy v0.5 runtimes without CJK fallback, keep English in `edit.captions` and overlay a transparent CJK PNG via `edit.graphics`).
   - **Soft-Blur vs Frosted Privacy Masks (`edit.redactions`)**: use opaque `"style": "frosted"` or `"solid_black"` for personal information, secrets, API keys, tokens, emails, usernames, private chat groups, and account avatars (blur retains source information); reserve `"style": "blur"` (`strength: 12–18`) strictly for non-sensitive cosmetic softening. When masking application sidebars, extend the opaque mask rect all the way to the window bottom edge so neither trailing list rows nor the bottom-left account badge leak, and verify in review PNGs.
   - **Smooth Continuous Pointer & Drag Rhythm**: for interactive Windows window demos, pass `--show-pointer` to `stagecut record --window <HWND>` (or align verified `dcc-cua` click timestamps and coordinates into `recording.events`) so `edit.style.cursor_style: "auto"` renders the animated cursor, pointing hand, expanding click ripples, and drag trails automatically. When recording horizontal/vertical drags (e.g. splitters, sliders, canvas nodes), capture dense `pointermove` events (~25–35 ms spacing) — StageCut tracks consecutive dense moves with 1:1 Catmull-Rom spline continuity rather than resetting spring animations mid-drag. Pair `edit.style.cursor_style: "auto"` and `edit.style.shortcut_style: "keycaps"`.
   - When zooming into a UI panel or parameter editor that drives a visible change elsewhere (such as a 3D Viewport in Maya, Blender, or Houdini), add a live Picture-in-Picture inset (`edit.insets`: `start_ms`, `end_ms`, `source_rect`, `position`, `width_ratio`, `label`) so viewers see both the focused interaction and the real-time result simultaneously.
   - When no delivery target or source rate is known, default to **30 fps** (`render.fps = 30`, `record --fps 30`, `encode-capture --fps 30`) for smooth real-time playback unless the user explicitly requests a different frame rate or slowdown.
   - Keep burned-in segmented chapter bars **opt-in by default** (omit `edit.chapters` unless the user explicitly requests a chaptered progress bar). When requested, `edit.chapters` renders along the **top edge by default** (`edit.style.chapter_bar_position: "top"` so player bottom controls never cover it).
   - Hold on the outcome before fading out. Use `edit.cover.at_ms = 0` for an opening fade, and export a separate thumbnail from the clearest outcome.
3. Run the **mandatory pre-encode + post-render QA loop**:

   ```bash
   # Pre-encode static lint & contact sheet (use --start-ms/--end-ms for fast slice previews while iterating)
   stagecut validate /abs/path/screenplay.json --json
   stagecut lint /abs/path/screenplay.json --json        # add --platform douyin for 9:16 social cuts
   stagecut review-sheet /abs/path/screenplay.json -o /abs/path/review.png --json
   ```

   Fix every `lint` warning (`caption_too_fast`, `static_scene_hold`, `multi_scene_ignored_overlay`, short holds, 9:16 safe-zone collisions, leaked tokens/paths; also act on `no_camera_motion` / `silent_explainer` advisories), and visually inspect the 3×3 `review.png` contact sheet.
4. Synthesize narration (when using `voiceover` / `--from-captions`), render to MP4 / VP9 WebM / GIF, and run **post-render audit + script-blind muted review** on the encoded video:

   ```bash
   stagecut narrate /abs/path/screenplay.json -o /abs/path/narration.json --out-screenplay /abs/path/paced.json --json
   stagecut render /abs/path/paced.json --narration /abs/path/narration.json -o /abs/path/demo.mp4 --json
   stagecut audit /abs/path/demo.mp4 --json
   stagecut review-sheet /abs/path/demo.mp4 -o /abs/path/demo_blind_sheet.png --blind --json
   stagecut review-strip /abs/path/demo.mp4 --at-ms 1500 --count 6 --step-ms 67 -o /abs/path/seam.png --blind --json
   ```

   Resolve any `audit` warnings (`cadence_mismatch` stutter, `flash_frame`, `mid_video_black_gap`, `audio_clipping`, loudness extremes). Perform a **Two-Pass Blind Review** ([Director Loop](references/director-loop.md)): first inspect the encoded video/contact strips **muted and without screenplay bias** (list what actually moved, cuts, text legibility, privacy coverage), diff against the brief, then verify audio/narration sync unmuted.

## 4. Specialized workflows

Read the reference matching your task:

- **Director operating loop** (`analyze-ref`, concept pitches, Styleframe -> DCC -> StageCut, fast `--dirty-only`/slice iteration, `audit` + blind muted review, `library` / `template`): [Director loop](references/director-loop.md)
- **Editing craft & coordinated style presets** (`stagecut preset`, hook timing, motion rhythm, 3-layer sound mix): [Editing craft](references/editing-craft.md)
- **Vibe Motion & AI-image creative workflows** (model-agnostic image generation + `float_3d`, `beat_pulse`, `light_leak`, particles, kinetic headlines): [Vibe Motion](references/vibe-motion.md)
- **HyperFrames, Remotion & `media-use` hybrid workflows**: [Ecosystem interop](references/ecosystem-interop.md)
- **Narration, subtitles, and graphics** (recorded voices, Edge TTS, System TTS, Piper, and transparent frame sequences): [Narration and graphics](references/narration-and-graphics.md)

- **PR submission demo videos** (GitHub PR / GitLab MR preview comment, media branch, reusable CI workflow): [PR demo workflow](references/pr-demo-workflow.md)
- **Real-web DOM annotation & bilingual translation walkthroughs** (`scripts/web_annotate.mjs`, bundled `@guidekit/sdk`, `stagecut guidekit web-sdk`, 1:1 2K sharpness, `auto-camera --focus-track`): [Web annotation walkthrough](references/web-annotation-walkthrough.md)
- **DCC-MCP & DCC Buddy showcases** (Maya, Blender, Houdini, 3ds Max, Unreal, Photoshop viewport capture, multi-agent overlay sync, before/after validation): [DCC showcase workflow](references/dcc-showcase-workflow.md)
- **Screenplay JSON reference** (clips, timeline, camera, cursor, overlays, audio, privacy): [Screenplay contract](references/screenplay-contract.md)
- **Capture & timing details** (`record`, `encode-capture`, `capture.mjs` pointer events): [Recorders and timing](references/recorders-and-timing.md)

## Rules & boundaries

- Never overwrite an existing artifact silently — StageCut refuses to overwrite output paths; pick a fresh output filename when iterating.
- Never publish secrets, API tokens, personal bookmarks, or internal filesystem paths in demo frames. Crop them out or use opaque `redactions`. Check the cover and all insets.
- Never fabricate visual verification: always inspect rendered review PNGs before claiming a video or screenshot is ready for a PR.
