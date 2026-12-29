---
name: dcc-demo-video
description: >-
  Produce polished DCC-MCP showcase demo videos and annotated before/after viewport captures
  for Maya, Blender, Houdini, 3ds Max, Unreal Engine, Photoshop, Godot, and Nuke by combining
  dccmcp typed tools, scoped DCC-CUA, dispatch-only DCC Buddy overlays, and StageCut screenplay rendering.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Cross-platform Windows/macOS/Linux. Pairs the independently installed dccmcp CLI and StageCut CLI (stagecut).
    # x-release-please-start-version
    version: "0.14.0"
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

Use the project-owned `dccmcp cua --` runtime for external browsers. For registered
DCC hosts use scoped `dccmcp ui-control` where advertised. Respect stricter workspace routes. Report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`
for the authorized target before the first observation or input. If the route
or any binding is missing, stop UI work and report the gap. Never switch to a
generic browser or desktop controller. Record real demonstrations with
StageCut on the same target. Keep raw footage, timestamps and matching
readback separate from illustrative overlays or replay.

Show a DCC Buddy pet only during an explicit, active MCP or CUA
dispatch. Ordinary conversation keeps the human portrait. A running
daemon or recording request alone never qualifies. Anchor feedback to the
bound window, suppress overlays for clean captures and clear them when the
task ends. Only matching readback earns a success cue.

```bash
dccmcp list
stagecut ensure-cua --status --json
stagecut doctor --json
stagecut record --list --json
```

- Read the StageCut build and release state from `doctor --json` under `runtime`. Report them separately from the DCC-CUA binding. Preserve `unknown`, `disabled` and `unverified` as reported. Check `capture.runtime` after recording.
- Reuse a suitable authorized DCC instance and disposable scene. If none exists, locate the documented host/plugin build and launch route, verify the tested version, and start an authorized isolated instance only when resources and permissions allow; never launch a conflicting duplicate host or touch unrelated scenes. If the required software, launch script or environment remains missing, ask the user to identify it. Do not replace the real viewport recording with a slide, chart, prerecorded unrelated footage, or an animated file-only explanation. For editable results, capture the actual native edit and independent save/reopen/readback in the same workflow.
- For an explicitly dispatched companion demonstration only, use `dcc-buddy ensure --capture-visible --json` if already available and authorized. Skip overlays for headless work.
- Sanitize the DCC viewport: hide personal shelves, internal studio paths, and private bookmarks.

## 2. Capture the exact DCC window

1. On Windows, match the HWND reported by DCC-CUA to the decimal `id` of
   a window in `stagecut record --list --json`. Use that ID for `--window`.
   Verify the PID and ownership through DCC-CUA. Stop if the binding changes
   or no window matches. For a floating panel, report both bindings.
2. Check the starting state through scoped `dccmcp ui-control`. Keep
   observation and input on that binding.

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

1. **Styleframe-First -> 3D/DCC Reveal (optional for hero showcase films)**: When creating a launch or creative 3D reel rather than a pure bug-fix capture, optionally generate a clean target Styleframe image first to lock composition, lighting, and palette, reconstruct/animate the real scene in Blender/Maya/Houdini via `dccmcp` at the target render FPS (`30 fps` default; never mix 24 fps source animation into a 60 fps container), and stitch the transformation using `stagecut template instantiate tpl_styleframe_dcc_reveal`.
2. Open with a stable view framed inside `edit.backdrop` (`desktop` Dusk/Ocean/Dawn preset by default). Caption each real operation concisely with `caption_position: "auto"` and `caption_theme: "auto"`. Check the entire line for collisions with the control and its result.
3. Hold a readable viewport. Pan only when the next action leaves the comfortable viewing area. Show a parameter and its viewport result together. Start with zero spotlights and keep nearby controls sharp. Keep important scene transitions at normal speed and shorten waits with `edit.clips`.
4. Hold the verified result for 1.5–3 seconds before fading out. Leave a clean opening for the fade-in. Use soft `blur` redactions for non-secret workspace text (or opaque `frosted`/`solid_black` for secrets) and keep important labels clear of both transitions.
5. Inspect key frames with `stagecut frame` / `stagecut review-strip`, then run `stagecut audit <out.mp4> --json` and a muted script-blind visual check on the **encoded** output (`stagecut review-sheet <out.mp4> --blind`) to catch cadence stutter, flash frames, or unmasked viewport leaks before publishing. For an instructional showcase, demonstrate a recoverable failure with a safe scene and verify the retry.

For 3D deliverables, complete the separate [model and scene review](references/dcc-capture-recipes.md#model-and-scene-review) before refinement. For host framing, see [DCC capture recipes](references/dcc-capture-recipes.md). For the full checklist, load the StageCut skill and read its Tool Demo Production reference.

Render as MP4 for direct sharing or an inline GitHub player. Use an explicit `.webm` output for VP9 evidence.
