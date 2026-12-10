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
   Use `dccmcp ui-control` for registered DCC instances and the official scoped
   `dccmcp cua --` route for browser or other applications. If the binding or
   project route fails, resolve it or report the failing stage.
4. Open a bounded session, observe the starting state, and verify readiness
   before starting capture. Use a fresh observation for state-dependent actions
   and verify resulting UI or scene state before advancing.

## Capture and edit

```bash
stagecut record --window WINDOW_ID --duration-ms 20000 -o raw.mp4 --json
```

- Once capture is running, make scene changes with typed `dccmcp call` operations.
  Use scoped UI input for visible gestures or controls the typed tools cannot
  express. Record timestamps against the footage clock and verify each result.
  Close the UI control session when the run ends.
- When the registered DCC adapter advertises trajectory recording, use
  `dccmcp ui-control recording-start` and `recording-stop` on the same scoped
  session. Match its clock origin and coordinates to the StageCut clip before
  adding supported events to the screenplay.
- Optionally use `dcc-buddy` on an interactive desktop when the visible
  companion aids the demo. Keep unrelated windows and sensitive scene data
  out of the frame.
- Start and finish with a steady viewport hold. Caption the actual operation, use a restrained camera move when detail matters, and fade around the clean holds. Review the key frames and full export. [Tool demo production](tool-demo-production.md)
- Render `demo.mp4` for chat or social sharing. Use `pr-demo.webm` when the
  deliverable is a PR or MR. For a static comparison, capture matching
  before/after PNGs and annotate with `stagecut annotate`.
