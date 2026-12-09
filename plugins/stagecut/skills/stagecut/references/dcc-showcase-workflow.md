# DCC-MCP & DCC Buddy Showcase Workflow

Combine typed `dccmcp` tools, optional `dcc-buddy` companion overlays, and `stagecut`
window capture + declarative screenplay rendering to produce high-clarity DCC demos
(Maya, Blender, Houdini, 3ds Max, Unreal Engine, Photoshop, Godot, Nuke).

## 1. Prepare a clean DCC stage

- Keep shelves, viewport HUD, and scene outliner free of internal paths, personal plugins, or sensitive assets.
- Discover live DCC instances with `dccmcp list` first. Never launch a replacement host if an authorized instance is already running.
- For multi-agent visual companionship, optionally start `dcc-buddy ensure --capture-visible --json` (omit in headless CI).

## 2. Bind the exact DCC window for StageCut

```bash
stagecut record --list --json
```

Locate the target DCC window's exact decimal `HWND` (Windows), window ID (Linux X11),
or window ID (macOS) matching the active DCC instance.

## 3. Record live DCC-MCP execution

Start a bounded window capture (or pair with `dcc-mcp-obs` when multi-source compositing is required), execute the consolidated `dccmcp call` batch, and save raw footage:

```bash
stagecut record --window <WINDOW_ID> --duration-ms 20000 -o /abs/path/dcc-raw.webm --json
```

Tip: Record timestamps (`source_ms`) of each major `dccmcp call` milestone (e.g. geometry creation, shader assignment, render preview) so your screenplay captions and camera zooms align with exact viewport changes.

## 4. Polish into a crisp VP9 showcase or before/after comparison

- **Trim slow cooks/renders**: split idle waits into separate `clips` with `speed: 3.0`–`4.0` while keeping hero camera orbits and final viewport reveals at `speed: 1.0`.
- **Zoom on parameters & node graphs**: add `camera` zooms (`1.3`–`1.8`) when modifying shader graphs, Attribute Editor values, or modifiers, then smoothly zoom back to `1.0` for the full viewport reveal.
- **Label tools clearly**: place concise `captions` (e.g. `"Create beveled proxy mesh via dccmcp"`, `"Assign PBR metallic shader"`) and `highlights` around updated viewport regions.
- **Verify keyframes**: render 3–4 PNGs with `stagecut frame ... --at-ms <ms>` and inspect every frame with `read_file` before running `stagecut render`.
- **Static before/after**: capture two matched viewport PNGs with `stagecut screenshot --window <WINDOW_ID>` and annotate both with `stagecut annotate`.
