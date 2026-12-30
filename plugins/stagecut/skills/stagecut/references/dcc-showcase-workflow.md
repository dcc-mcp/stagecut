# DCC-MCP and DCC-CUA Showcase Workflow

Use typed DCC-MCP tools for scene operations, scoped DCC-CUA for interface
interaction, and StageCut to record and render the visible result.

## Bind the application

1. Read the installed `dcc-cua` skill and run `stagecut ensure-cua --status --json`. Run
   `stagecut ensure-cua` when the component is present and its shared host needs to start.
2. Discover the existing DCC instance with `dccmcp list`. Use the official
   `dccmcp cua -- list --on-screen` metadata route to verify ownership and PID.
   On Windows, match the authorized HWND to the decimal window `id` in
   `stagecut record --list --json`. Stop if the window is absent or the binding changes.
3. Report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`
   for the authorized target before any observation or input. Use the
   project dcc-cua provider through scoped DCC-MCP `ui-control`. If the
   binding or route is unavailable, stop UI work and report the gap.
   Never substitute generic desktop or browser control.

4. Open a bounded session, observe the starting state, and verify readiness
   before starting capture. Use a fresh observation for state-dependent actions
   and verify resulting UI or scene state before advancing.

## Record a floating tool inside its DCC host

Bind two windows when a panel floats over Maya or another host. The camera uses
the main window's HWND. Input uses the tool panel's HWND. Verify the PID and
owner relationship with DCC-CUA and report both bindings. Place the panel
where its controls, the relevant viewport area, and any window-edge companion
fit inside the camera bounds.

For an explicitly dispatched companion walkthrough only, reuse the shared
DCC Buddy worker. An `agent-buddy ensure --json`
receipt identifies the worker PID and endpoint. Check the same worker when CLI
and CUA both report activity. If the worker excludes its overlay from capture,
describe the recording as host-only. Label any separate renderer replay with
its source and timing.

On Windows, StageCut captures the selected HWND client area with Windows
Graphics Capture. Capture and input have separate contracts. A target can be
captured while it is not foreground, but physical DCC-CUA input requires the
same exact target to be foreground and unobscured. A separate popup may be
outside the selected client area. Take a scoped DCC-CUA host snapshot using the
normal clean capture handoff, finish the host observation, then attach the
panel actor. Activate the host and inspect a StageCut sample before the take:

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
stagecut record --window WINDOW_ID --duration-ms 20000 \
  --status-file raw.status.jsonl -o raw.mp4 --json
```

When a controller needs to wait for a safe first frame, watch the status file.
The `ready` event is published only after a non-uniform first frame has reached
the encoder. It carries the `first_verified_frame` time origin. Do not send
input on a fixed sleep or because the output path exists. The `stopped` event
is the final receipt and the `failed` event is terminal.

- Once capture is running, make scene changes with typed `dccmcp call` operations,
  and yield between calls so docked panels (Outliner, Channel Box, Layer Editor)
  finish repainting before any UI interaction or capture.
- Use **real scoped DCC-CUA mouse clicks and drags** (`dccmcp ui-control act`) whenever demonstrating interactive rig pulling/stretching
  (dragging a viewport manipulator or control curve up/down), Channel Box slider
  drags, or Display Layer/attribute toggles. Never synthesize fake `click`/`drag`
  events over empty or unrepainted UI panels; audit each event timestamp with
  `stagecut frame` to prove the cursor lands on a visible, live control.
- Close the UI control session (`dccmcp ui-control stop`) when the run ends.
- When the registered DCC adapter advertises trajectory recording, use
  `dccmcp ui-control recording-start` and `recording-stop` on the same scoped
  session. Match its clock origin and coordinates to the StageCut clip before
  adding supported events to the screenplay.
- Prefer the DCC-CUA native recording path when confirmed input, target-process
  audio, and exact provenance are required together. Its `recording_state`
  reports `ready` after the first encoded frame and exposes bounded live input
  counters. Its finalized manifest contains the hashed
  `dcc-cua-native-input-v1` sidecar that `stagecut import-cua` verifies before
  adding gestures. Never infer clicks from pixels when the native sidecar is
  available.
- Show a DCC Buddy pet only during an explicit, active MCP or CUA
  dispatch. Ordinary conversation keeps the human portrait. A running
  daemon or recording request alone never qualifies. Anchor feedback to the
  bound window, suppress overlays for clean captures and clear them when the
  task ends. Only matching readback earns a success cue.
  Avoid following the operator’s unrelated pointer. Keep sensitive scene data out of frame.

- Compare the recording receipt's duration and observed frame count with the action clock. If capture falls behind, use a smaller verified host window or a sustainable frame rate for the next take. Place cues against the recorded frame times.
- Start and finish with a steady viewport hold. Caption the actual operation, use a restrained camera move when detail matters, and fade around the clean holds. For plugin demos and parameter/toggle walkthroughs, explicitly show plugin loading, doc-aligned usage, visible click ripples or labeled highlights (or Buddy cues), and a verified scene/output readback. [Tool demo production](tool-demo-production.md#plugin-and-composite-tool-demo-standard)
- Render `demo.mp4` for chat or social sharing. Use `pr-demo.webm` when the
  deliverable is a PR or MR. For a static comparison, capture matching
  before/after PNGs and annotate with `stagecut annotate`.

## DCC Buddy visuals

Use [Artwork 0.2.0-rc.1](https://github.com/dcc-mcp/artwork/tree/93d5f7b55ddb6877c1e3857d3e64252e6b17d667).
Resolve the paths below from that revision’s repository root, even when the
skill is installed separately. Verify the source bytes against the
[bundled SHA-256 list](artwork.lock.json).

Before designing or changing a DCC-MCP interface or visual, read `README.md`,
`studio/system.json`, `studio/ui/README.md`, `studio/ui/tokens.css` and
`studio/brand/README.md` in **dcc-mcp/artwork**. Reuse shared components and
semantic tokens across desktop, mobile, web and embedded DCC panels. Adapt the
layout to actual space, DPI and input method. Pin the source version and file
SHA-256 values downstream.

For an embedded panel, use the native controls and live theme first.
Resolve `studio/ui/hosts/profiles.json` by `hosts[].id`, `aliasIds` or a
verified `aliases` match. Use that host's `defaultTheme` and explicit
light or dark defaults only for missing values. Match native color, hover,
focus, selection, density and DPI. Respect `reserve` and `submitMode` in
their keyboard scope. Restore `focus` on exit. Require a documented profile
and native comparison before claiming support for another host.

Use **DCC Buddy** for product names in UI, docs, service labels and package
captions. Use `dcc-buddy`, `DCC_BUDDY` or `DccBuddy` for new product identifiers.
Preserve existing CLI, IPC, package, repository, schema and environment names.
Keep DCC-MCP for the protocol and organization. Pair the Studio companion mark
with original workflow art and a plain host name. Omit vendor marks by default.
Use Buddy Ink Display for covered short titles, system fonts for controls and
body text, and semantic theme colors with visible labels.

## Model and scene review

For every 3D model, accessory and assembled scene, follow
[`studio/production/ORBIT.md`](https://github.com/dcc-mcp/artwork/blob/93d5f7b55ddb6877c1e3857d3e64252e6b17d667/studio/production/ORBIT.md)
at the revision in the [bundled Artwork lock](artwork.lock.json).
Reopen the actual deliverable and render a full 360° baseline movie before
making changes.
Rotate a single asset at fixed orthographic scale or orbit the camera around
the intact, frozen scene. Keep occluders and add separate passes for hidden
parts. Check the encoded movie with FFprobe, then decode at least 12 views
with FFmpeg at 30° intervals from 0° to 330° without a duplicate end frame.
Inspect 90° and 270° at full resolution. Compare every angle with the
reference for silhouette, assembly, contact, intersections, occlusion and
lighting. Mark inferred views. If a previous version exists, compare it at
the same angles too. For a first version, keep the baseline for later reviews.

After any fix, export from the editable source, reopen the result, render
a new movie and repeat the decoded review at matching angles. Keep the
baseline and every revised movie with settings, per-angle notes, source and
export hashes, and a list of unverified receivers. Geometry changes invalidate
prior evidence. A hero frame or process recording cannot establish this review.
