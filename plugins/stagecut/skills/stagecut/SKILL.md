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

## 1. Preflight the StageCut CLI

Check whether `stagecut` is available on `PATH`, via `STAGECUT_BIN`, or through the
bundled resolver script (`scripts/stagecut.sh` on macOS/Linux, `scripts/stagecut.cmd` on Windows):

```bash
stagecut --version
stagecut doctor --json
```

- `stagecut doctor --json` verifies replaceable LGPL 2.1 FFmpeg 8.1 shared libraries
  (`libavutil 60`, `libavcodec 62`, `libavformat 62`, `libavfilter 11`, `libswscale 9`). MP4 needs the current StageCut FFmpeg bundle with OpenH264 and AAC.
- `stagecut annotate` works standalone without FFmpeg.
- Use `stagecut --version` to identify the runtime. StageCut follows `dcc-mcp-update-policy/v1` (`ask` default): a cached `stagecut_update` notice may appear on stderr while `--json` stdout stays unchanged. Run `stagecut update check --json` for a fresh check; when `auto_eligible` is `true` (`policy` is `auto` and `same_major` is `true`), run `stagecut update apply --auto` (which revalidates `auto` + same-major before installing); otherwise ask the user before invoking `stagecut update apply`. Users can opt into automatic same-major updates via `stagecut update policy set auto --yes` (or disable checks with `off` / `STAGECUT_NO_UPDATE_CHECK=1` / `DCC_MCP_DISABLE_UPDATE_CHECK=1`). Updates refresh matching StageCut Skills alongside the runtime; when `reload_required` is true, advise the user/agent to reload the StageCut Skill.
- If `stagecut` is not installed yet, ask user consent before downloading a verified
  release archive from `https://github.com/dcc-mcp/stagecut/releases` (and verifying
  `SHA256SUMS.txt`), or build locally with `cargo build --release` and `scripts/build-ffmpeg.sh`.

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

- Record silently unless audio is part of the demonstrated behavior (`--system-audio` on macOS).
- Prefer a bound window for application walkthroughs. On Windows, `--window` uses Windows Graphics Capture for the selected client area. Capture passively first and verify a sample frame. Leave focus unchanged for browser and native semantic actions that support background delivery. Reserve foreground work for controls that require physical input. Never repeat an action with an uncertain result. Use separate evidence for menus hosted in a different window.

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
   - Use `camera` zoom (`1.2`–`2.2`) to smoothly zoom-to-center on dense panels, small buttons, or hero 3D viewport details so the active subject sits comfortably centered in the frame.
   - When zooming into a UI panel or parameter editor that drives a visible change elsewhere (such as a 3D Viewport in Maya, Blender, or Houdini), add a live Picture-in-Picture inset (`edit.insets`: `start_ms`, `end_ms`, `source_rect`, `position`, `width_ratio`, `label`) so viewers see both the focused interaction and the real-time result simultaneously.
   - Use timed `edit.captions` (automatically balanced multi-line wrapped with adaptive font sizing inside an 84% title-safe width) and `edit.highlights` to identify the actual operation. Use verified `recording.events` for click or keyboard badges and `edit.redactions` for sensitive regions.
   - For a desktop presentation, set `edit.backdrop` to `{}` or choose a wallpaper, padding, radius and shadow. Use timed `edit.spotlights` to dim or blur around a panel or the recorded cursor. Keep sensitive details under `frosted` or `solid_black` masks. [Framing, focus and masks](references/screenplay-contract.md#desktop-framing)
   - For interactive tutorials use `edit.style.cursor_style: "auto"` and `edit.style.shortcut_style: "keycaps"` with real recorded events. Windows window capture supports opt-in `--show-keys` for game movement keys and Ctrl+F.
   - Default to **30 fps** (`render.fps = 30`, `record --fps 30`, `encode-capture --fps 30`) for smooth real-time playback unless the user explicitly requests a different frame rate or slowdown.
   - Keep burned-in segmented chapter bars **opt-in by default** (omit `edit.chapters` unless the user explicitly requests a chaptered progress bar). When requested, `edit.chapters` renders a subtle borderless per-segment progress bar along the **top edge by default** (`edit.style.chapter_bar_position: "top"` so native player bottom seek bars never cover it; `"bottom"` is also available for borderless/kiosk embeds). Use short 1–2 word titles per segment, and optionally configure `edit.watermark` (`image`, `text`, `position`: `top_left`/`top_right`/`bottom_left`/`bottom_right`, `opacity`, `height`, `margin`) for brand logos or watermarks.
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
