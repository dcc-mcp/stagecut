---
name: stagecut-capture-screenshot
description: >-
  Capture, annotate, or redact a StageCut screenshot. Use for still evidence of a UI change or a before and after pair.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Windows, macOS, and Linux.
    # x-release-please-start-version
    version: "0.14.0"
    # x-release-please-end
    search-hint: "stagecut capture screenshot pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-capture-screenshot/SKILL.md
---

# Capture a Screenshot

Use supplied images or capture the relevant application state from the requested
revision. For live capture, bind the exact target via project-owned DCC-CUA and
report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>` before the first
observation or input. Use `dccmcp cua --` or an advertised DCC `ui-control` route.
Match the bound source using `stagecut record --list --json`, then run
`stagecut screenshot --window WINDOW_ID -o ./raw.png --json`.

Use the same fixture, viewport, and scale on both revisions for before and after
comparisons. Label both states. In a headless environment, annotate supplied
images or hand off the exact capture states.

Pass `stagecut annotate raw.png annotations.json -o ./review.png --json` a JSON
object with optional `caption`, `highlights`, and `redactions`. Use pixel
rectangles with `x`, `y`, `width`, and `height` within the source image.
Plain redaction rectangles produce opaque frosted panels. To choose a style, use
`{"rect":{"x":10,"y":12,"width":96,"height":24},"style":"solid_black"}`.
Use `frosted` or `solid_black` for sensitive credentials/secrets. For cosmetic privacy
in UI screenshots (emails, usernames, non-secret workspace paths), prefer soft
spotlight-style `"blur"` (`strength: 12–18`, translucent frosted bokeh veil) so the
redacted region feels natural rather than looking like a broken black/white box.
Annotation works without FFmpeg. Open the rendered PNGs and verify legibility
and every mask before sharing.
