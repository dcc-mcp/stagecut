---
name: stagecut
description: >-
  Record desktop, browser, and DCC-MCP application walkthroughs and render declarative JSON
  screenplays into shareable MP4 demos, VP9 WebM PR demos, and annotated PNG screenshots with
  StageCut. Use when creating a PR demo video, recording a DCC-MCP showcase (Maya, Blender,
  Houdini, 3ds Max, Unreal, Photoshop, Godot), demonstrating a tool or Skill publishing workflow,
  capturing browser UI flows, or annotating
  before/after screenshots with highlights, redactions, and captions.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Cross-platform Windows/macOS/Linux. Uses the independently installed StageCut CLI (stagecut) with replaceable LGPL 2.1 FFmpeg 8.1 shared libraries.
    # x-release-please-start-version
    version: "0.5.0"
    # x-release-please-end
    search-hint: "stagecut demo video PR demo pull request video DCC showcase screen recording screenplay VP9 WebM screenshot annotate caption highlight redact before after 演示视频 工具演示 Skill 上架 运镜 字幕 PR视频 录屏 标注 截图"
    tags: "stagecut, demo-video, pr-demo, dcc-showcase, screen-recording, screenplay, screenshot-annotation, vp9, webm, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut/SKILL.md
---

# StageCut — Demo Video, PR Walkthrough & Screenshot Toolkit

Use StageCut (`stagecut`) to turn live desktop, browser, or DCC-MCP workflows into
compact H.264 MP4 for chat and social sharing, VP9 WebM for PR demos, and annotated PNG screenshots.

## Choose the right format first

| Situation | Format | Commands |
| --- | --- | --- |
| Static UI state, layout tweak, or Before / After comparison | Annotated PNG screenshot | `stagecut screenshot` → `stagecut annotate` |
| Interactive web, desktop or DCC walkthrough | H.264 yuv420p MP4 (1280×720 at 30 fps by default) | DCC-CUA + `stagecut record` → `frame` → `render` |
| PR/MR video | VP9 WebM (10–30 s) | `stagecut render screenplay.json -o pr-demo.webm` |
| DCC-MCP scene edit, viewport modeling, rigging, or shader showcase | DCC showcase video or side-by-side PNG | `dccmcp` + scoped DCC-CUA + `stagecut record --window <HWND>` → `render` |

## Plan the walkthrough

When the user supplies a storyboard, arrow-marked screenshots or words to find, use
[`stagecut storyboard`](references/storyboards.md) to plan the focus regions before recording. Verify each actual control on the bound window. After capture, apply the shots to the recorded screenplay, preserving the verified input events.

Record the actual tool against a safe input. Show what it does, the named operation, and the verified result. Keep the active tool and the affected subject clearly composed together, use real DCC-CUA mouse clicks and drags for interactive rig pulling or UI toggles (never fabricate clicks over blank or unrepainted panels; audit every click frame with `stagecut frame`), pair headless/typed steps with labeled `edit.highlights` or dispatch-only DCC Buddy cues, and for plugin demos show plugin loading, official-doc-aligned usage, and verified output. Hold before the first action and after the result, use a gentle opening and closing fade, and caption visible control names. [Tool demo production](references/tool-demo-production.md)

Choose the story structure for a PR demo, showcase, demo reel, or how-to. [Demo formats](references/demo-formats.md)

Choose the establishing view before recording. Prefer the intended scene camera for a 3D shot. For an object without a usable shot camera, frame its bounds and choose an angle that shows its silhouette and depth. For a tool, establish the complete interface and the content it affects. Rehearse the wide view, the eased move to the detail and the return at the final player size. [Subject and tool framing](references/demo-formats.md#frame-the-subject-and-the-tool)

When the viewer asks to see how an asset was made, stage a **technical showcase**. Record the construction in the real hosts. Plan the meaningful mouse edit, the visible response, and the native result to verify at each handoff. Use a short UI walkthrough for a single control change. [Technical showcase staging](references/demo-formats.md#technical-showcase-staging)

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
For application UI use scoped project dcc-cua through the DCC-MCP
`ui-control` route. Report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`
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
# Record a specific window (e.g., Maya, Blender, Unreal, Electron, browser)
stagecut record --window WINDOW_ID --duration-ms 12000 -o /abs/path/raw.mp4 --json
# Or capture a single clean PNG
stagecut screenshot --window WINDOW_ID -o /abs/path/raw.png --json
```

- Record silently unless audio is part of the demonstrated behavior (`--system-audio` on macOS), or mix fitting BGM/voiceover at render time via `--narration narration.json`.
- Prefer a bound window (`stagecut record --window <HWND>`) for application walkthroughs — do not rely on `dcc-cua` MCP `start_recording` (which requires `DCC_CUA_RECORDING_OUTPUT_ROOT`), and do not treat benign `1×1` `WS_EX_TOPMOST` helper windows (such as `WeMail` at `(0,0)`) as a WGC recording blocker. On Windows, `--window` uses Windows Graphics Capture directly on the target HWND client area.
- **Occluded Electron / Chromium / WebView2 windows**: backgrounded Chromium/Electron apps (e.g. WorkBuddy, VS Code, Electron clients) may suspend D3D swapchain repaints and yield an all-white/uniform sample frame when occluded. Bring the target window un-occluded to the foreground (`dcc-cua` `snapshot` with `activate_before: true`), verify a non-blank `stagecut screenshot --window <HWND>` (checking `warnings` is empty), and only then record. Reserve foreground work for controls that require physical input or compositor paint. Use separate evidence for menus hosted in a different window.

### Browser recordings and existing capture manifests

For DCC-MCP web, AuroraView and embedded browser demonstrations, bind the
authorized window with project dcc-cua through DCC-MCP `ui-control` first.
Keep observation and input on that route. If the binding fails, stop and
report the missing prerequisite.

Outside those projects and any explicit dcc-cua request, `scripts/capture.mjs`
is available when a CDP recording is specifically requested. For an existing
capture manifest, encode the recorded frames and timestamps offline.

```bash
stagecut encode-capture /abs/path/capture-dir/manifest.json -o /abs/path/raw.mp4 --json
```

See [Recorders & event timing](references/recorders-and-timing.md) for coordinate normalization and FPS rules.

## 3. Compose and visually verify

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
   - **Camera Pan & Zoom First (`edit.camera`)**: use silky `camera` keyframes (`[hold_end, arrive, hold_leave, return]` with `zoom: 1.2–1.65`) to pan and center bottom, corner, or dense regions *before* or *with* spotlights. Never highlight or spotlight an edge/bottom control without centering it smoothly in frame.
   - **Studio Backdrop Default (`edit.backdrop`)**: always include `edit.backdrop` (e.g. `{"source": {"kind": "desktop", "preset": "dusk"}, "padding": 36, "radius": 16, "shadow": 0.44}` — presets: `ocean`, `dusk`, `dawn`, or a matched `gradient`/`solid`/`video` backdrop) unless raw unframed footage is explicitly requested.
   - **Restrained, Gentle Spotlights (`edit.spotlights`)**: use spotlights sparingly — 2–4 high-impact beats per 30–60s video (`dim: 0.24–0.34`, `blur: 4–6`, `feather: 44–56`, `shape: "rounded_rect" | "ellipse"`) — so the rest of the workspace remains legible rather than dark or cluttered.
   - **Adaptive Captions (Zero Overlap, Contrast & Size)**: keep `edit.style.caption_position: "auto"` (automatically lifts captions to Top whenever an active spotlight or highlight covers the bottom third, or override individual `Caption.position`: `"top"`/`"bottom"`), keep `edit.style.caption_theme: "auto"` (renders crisp frosted light-glass pills on dark UIs and dark obsidian pills on light UIs — never dark-on-dark), and keep `edit.style.caption_scale` near `1.0` (`0.6..=1.6`, automatically scaled proportionally to effective 16:9 canvas height) with concise single-line captions.
   - **Soft-Blur vs Frosted Privacy Masks (`edit.redactions`)**: prefer `"style": "blur"` (`strength: 12–18`, spotlight-style frosted Gaussian defocus) for cosmetic privacy in UI demos (emails, usernames, non-secret local paths) so obscured regions read smoothly rather than like a broken black/white box; use opaque `"style": "frosted"` or `"solid_black"` strictly for secrets/API keys/tokens.
   - **Smooth Continuous Pointer & Drag Rhythm**: when recording horizontal/vertical drags (e.g. splitters, sliders, canvas nodes), capture dense `pointermove` events (~25–35 ms spacing) — StageCut tracks consecutive dense moves with 1:1 Catmull-Rom spline continuity rather than resetting spring animations mid-drag. Pair `edit.style.cursor_style: "auto"` and `edit.style.shortcut_style: "keycaps"`.
   - When zooming into a UI panel or parameter editor that drives a visible change elsewhere (such as a 3D Viewport in Maya, Blender, or Houdini), add a live Picture-in-Picture inset (`edit.insets`: `start_ms`, `end_ms`, `source_rect`, `position`, `width_ratio`, `label`) so viewers see both the focused interaction and the real-time result simultaneously.
   - Default to **30 fps** (`render.fps = 30`, `record --fps 30`, `encode-capture --fps 30`) for smooth real-time playback unless the user explicitly requests a different frame rate or slowdown.
   - Keep burned-in segmented chapter bars **opt-in by default** (omit `edit.chapters` unless the user explicitly requests a chaptered progress bar). When requested, `edit.chapters` renders along the **top edge by default** (`edit.style.chapter_bar_position: "top"` so player bottom controls never cover it).
   - Hold on the outcome before fading out. Use `edit.cover.at_ms = 0` for an opening fade, and export a separate thumbnail from the clearest outcome.
3. Render and visually inspect 2–4 review PNG frames BEFORE full encoding:

   ```bash
   stagecut frame /abs/path/screenplay.json --at-ms 1500 -o /abs/path/review-1.png
   ```

   Inspect review PNGs for clipped controls, legible captions, accurate redactions, and cursor placement. Watch the full render for timing and audio.
4. Render a compact MP4 for sharing or a GitHub inline player. Use an explicit `.webm` path for VP9 evidence:

   ```bash
   stagecut render /abs/path/screenplay.json -o /abs/path/demo.mp4 --json
   ```

## 4. Specialized workflows

Read the reference matching your task:

- **Narration, subtitles, and graphics** (recorded voices, Edge TTS, Piper, ImageGen and transparent Remotion frame sequences): [Narration and graphics](references/narration-and-graphics.md)

- **PR submission demo videos** (GitHub PR / GitLab MR preview comment, media branch, reusable CI workflow): [PR demo workflow](references/pr-demo-workflow.md)
- **DCC-MCP & DCC Buddy showcases** (Maya, Blender, Houdini, 3ds Max, Unreal, Photoshop viewport capture, multi-agent overlay sync, before/after validation): [DCC showcase workflow](references/dcc-showcase-workflow.md)
- **Screenplay JSON reference** (clips, timeline, camera, cursor, overlays, audio, privacy): [Screenplay contract](references/screenplay-contract.md)
- **Capture & timing details** (`record`, `encode-capture`, `capture.mjs` pointer events): [Recorders and timing](references/recorders-and-timing.md)

## Rules & boundaries

- Never overwrite an existing artifact silently — StageCut refuses to overwrite output paths; pick a fresh output filename when iterating.
- Never publish secrets, API tokens, personal bookmarks, or internal filesystem paths in demo frames. Crop them out or use opaque `redactions`. Check the cover and all insets.
- Never fabricate visual verification: always inspect rendered review PNGs before claiming a video or screenshot is ready for a PR.
