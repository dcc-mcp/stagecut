---
name: dcc-demo-video
description: >-
  Produce polished DCC-MCP showcase demo videos and annotated before/after viewport captures
  for Maya, Blender, Houdini, 3ds Max, Unreal Engine, Photoshop, Godot, and Nuke by combining
  dccmcp typed tools, scoped DCC-CUA, optional dcc-buddy overlays, and StageCut screenplay rendering.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Cross-platform Windows/macOS/Linux. Pairs the independently installed dccmcp CLI and StageCut CLI (stagecut).
    # x-release-please-start-version
    version: "0.5.0"
    # x-release-please-end
    search-hint: "DCC demo video DCC-MCP showcase Maya Blender Houdini 3ds Max Unreal Photoshop viewport recording dcc-buddy stagecut 演示视频 录制"
    tags: "dcc-mcp, dcc-showcase, demo-video, maya, blender, houdini, 3dsmax, unreal, photoshop, stagecut, dcc-buddy"
  openclaw:
    emoji: "🎥"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/dcc-demo-video/SKILL.md
---

# DCC Demo Video — Showcase Production for DCC-MCP

Turn live DCC-MCP operations into shareable MP4 showcase reels and
annotated before/after viewport comparisons.

## 1. Preflight DCC-MCP and StageCut

```bash
dccmcp list
stagecut ensure-cua --status --json
stagecut doctor --json
stagecut record --list --json
```

- Reuse the existing authorized DCC instance and scene — never launch a duplicate host.
- On interactive desktops where visual agent companionship adds clarity, optionally run `dcc-buddy ensure --capture-visible --json`. Skip `dcc-buddy` in headless CI.
- Sanitize the DCC viewport: hide personal shelves, internal studio paths, and private bookmarks.

## 2. Capture the exact DCC window

1. Match the target DCC window from `stagecut record --list --json` (exact `HWND` / X11 window ID / macOS window ID).
2. Discover the PID and native HWND through the official DCC-CUA metadata route and report
   `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>` before the first observation or input.
   Check the starting state with scoped `dccmcp ui-control` for the registered instance.
3. Capture a clean starting screenshot if producing a Before / After pair:

   ```bash
   stagecut screenshot --window <WINDOW_ID> -o /abs/path/before.png --json
   ```

4. Start a bounded recording while driving scene changes through typed `dccmcp call` batches.
   Use the same scoped DCC-CUA window for visible interface gestures and verify the state after each action:

   ```bash
   stagecut record --window <WINDOW_ID> --duration-ms 20000 -o /abs/path/dcc-raw.mp4 --json
   ```

5. Log the `source_ms` timestamps of each major pipeline stage (modeling, rigging, lookdev, lighting, render preview).

## 3. Compose and review

1. Open with a stable view identifying the tool and scene. Caption the real operation as it occurs, using the command, panel, or control name.
2. Push in when a node or parameter is difficult to see. Hold through the change, then return to the overview for the result. Keep important scene transitions at normal speed and shorten waits with `edit.clips`.
3. Hold the verified result for 1.5–3 seconds before fading out. Leave a clean opening for the fade-in. Use `edit.redactions` for sensitive regions and keep important labels clear of both transitions.
4. Inspect key frames with `stagecut frame` and watch the full export. For an instructional showcase, demonstrate a recoverable failure with a safe scene and verify the retry.

For host framing, see [DCC capture recipes](references/dcc-capture-recipes.md). For the full checklist, load the StageCut skill and read its Tool Demo Production reference.

Render as MP4 for direct sharing or an inline GitHub player. Use an explicit `.webm` output for VP9 evidence.
