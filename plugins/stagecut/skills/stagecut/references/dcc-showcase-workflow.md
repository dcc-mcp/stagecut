# DCC-MCP and DCC-CUA Showcase Workflow

Use typed DCC-MCP tools for scene operations, scoped DCC-CUA for interface
interaction, and StageCut to record and render the visible result.

## Bind the application

1. Read the installed `dcc-cua` skill and run `stagecut ensure-cua --status --json`. Run
   `stagecut ensure-cua` when the component is present and its shared host needs to start.
2. Discover the existing DCC instance with `dccmcp list`. Use the official
   `dccmcp cua -- list --on-screen` metadata route to identify the window and match
   its native ID with `stagecut record --list --json`.
3. Before the first application observation or input, report
   `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>` for the exact target.
   Use the canonical **`dccmcp cua --`** route (`dcc-cua` resident Host) as the
   primary UI-control interface for DCC, browser, and desktop windows; treat
   `dccmcp ui-control` only as a legacy adapter-sidecar fallback when an adapter
   explicitly advertises `ui_control__*`. If the binding or project route fails,
   resolve it or report the failing stage.
4. Open a bounded session, observe the starting state, and verify readiness
   before starting capture. Use a fresh observation for state-dependent actions
   and verify resulting UI or scene state before advancing.

## Record a floating tool inside its DCC host

Bind two windows when a panel floats over Maya or another host. The camera uses
the main window's HWND. Input uses the tool panel's HWND. Verify the PID and
owner relationship with DCC-CUA and report both bindings. Place the panel
where its controls, the relevant viewport area, and any window-edge companion
fit inside the camera bounds.

Use the shared Buddy worker for the walkthrough. An `agent-buddy ensure --json`
receipt identifies the worker PID and endpoint. Check the same worker when CLI
and CUA both report activity. If the worker excludes its overlay from capture,
describe the recording as host-only. Label any separate renderer replay with
its source and timing.

On Windows, StageCut samples the visible desktop region inside the specified
window. An overlapping app can enter the recording. Take a scoped DCC-CUA
host snapshot with the shared worker's normal capture handoff, finish the
host observation, then attach the panel actor. Activate the host and inspect a
StageCut sample before the take:

```bash
stagecut screenshot --window HOST_HWND -o host-sample.png --json
```

The sample must show recognizable host UI and the verified panel. For a Buddy
demo, confirm that the intended companion is visible as well. Recheck after a
window move, DPI change or focus change. Discard any take containing an
unrelated application. Recording the transparent overlay HWND alone produces
companion-layer footage.

## Capture and edit

```bash
stagecut record --window WINDOW_ID --duration-ms 20000 -o raw.mp4 --json
```

- Once capture is running, make scene changes with typed `dccmcp call` operations,
  and yield between calls so docked panels (Outliner, Channel Box, Layer Editor)
  finish repainting before any UI interaction or capture.
- Use **real scoped DCC-CUA mouse clicks and drags** (`dccmcp ui-control act` /
  `dccmcp cua --`) whenever demonstrating interactive rig pulling/stretching
  (dragging a viewport manipulator or control curve up/down), Channel Box slider
  drags, or Display Layer/attribute toggles. Never synthesize fake `click`/`drag`
  events over empty or unrepainted UI panels; audit each event timestamp with
  `stagecut frame` to prove the cursor lands on a visible, live control.
- Close the UI control session (`dccmcp ui-control stop`) when the run ends.
- When the registered DCC adapter advertises trajectory recording, use
  `dccmcp ui-control recording-start` and `recording-stop` on the same scoped
  session. Match its clock origin and coordinates to the StageCut clip before
  adding supported events to the screenplay.
- **Keep `dcc-buddy` anchored to the bound target window (default ON)**: Whenever
  a StageCut showcase operates on a bound DCC or application window (exact `pid`/`hwnd`),
  `dcc-buddy` must attach to and follow that bound window (viewport/header dock or active
  control focus), **not** follow the human user's live mouse cursor (which may be working
  in another window during capture). Free-roaming placement is only for unbound/idle states.
  Show the companion by default on interactive desktops unless the user explicitly asks to
  disable the agent buddy overlay for a host-only recording. Keep unrelated windows and
  sensitive scene data out of the frame.
- Compare the recording receipt's duration and observed frame count with the action clock. If capture falls behind, use a smaller verified host window or a sustainable frame rate for the next take. Place cues against the recorded frame times.
- Start and finish with a steady viewport hold. Caption the actual operation, use a restrained camera move when detail matters, and fade around the clean holds. For plugin demos and parameter/toggle walkthroughs, explicitly show plugin loading, doc-aligned usage, visible click ripples or labeled highlights (or Buddy cues), and a verified scene/output readback. [Tool demo production](tool-demo-production.md#plugin-and-composite-tool-demo-standard)
- Render `demo.mp4` for chat or social sharing. Use `pr-demo.webm` when the
  deliverable is a PR or MR. For a static comparison, capture matching
  before/after PNGs and annotate with `stagecut annotate`.
