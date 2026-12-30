# Recorders, Coordinates & Event Timing

Check the StageCut build in `doctor --json` or `record --list --json` under
`runtime`. With `record --json`, read stderr as JSON lines, including the
`stagecut_runtime` startup event. Parse stdout separately as the final report.
The adjacent capture JSON from `record` and `encode-capture` preserves the
snapshot in `capture.runtime`. This identifies the recorder or encoder build.
Keep it separate from the DCC-CUA runtime and the screenplay schema version.

| `update_status` | How to interpret the report |
| --- | --- |
| `current` or `ahead` | The cached stable release is equal to or older than the current version. |
| `available` | A newer release lists a checksum for this platform. Follow the update policy outside the take. |
| `unverified` | The tag is newer, but the platform package could not be verified. |
| `unknown` or `disabled` | No fresh result is available. Preserve that state in the handoff. |

Only `available` reports `update_available: true`. Unknown, disabled and
unverified checks report null. With older builds, check `stagecut --version`
and the command's help before choosing flags.

## Native host recording (`stagecut record`)

- **Windows** uses Windows Graphics Capture (WGC) and Direct3D 11 for both `--window` (`CreateForWindow`) and per-display `--screen` (`CreateForMonitor`, isolating multi-monitor refresh rates and DPI scaling). When hardware D3D11 device creation fails, WGC automatically falls back to WARP software rendering (`wgc-warp`). If WGC itself is unavailable, `--screen` falls back to cached GDI (`gdi-cached`) while `--window` returns an error without substituting desktop pixels. Screen IDs are `"0"`, `"1"`, etc. Window IDs are decimal `HWND` strings. Window capture runs directly against the selected `HWND` via `CreateForWindow`. Use `--status-file <JSONL>` when a controller must wait for a verified first frame. Its `ready` event follows non-uniform-frame validation and first encode, and uses `first_verified_frame` as the time origin. Keep the target window restored and maintain its size. For Electron / Chromium / WebView2 windows whose compositor suspends while occluded, activate the window (`dcc-cua` `snapshot` with `activate_before: true`) before capturing. If the capture backend cannot bind to the selected window, StageCut returns an error without falling back to desktop pixels. Pass `--show-pointer` on Windows `--window` captures to sample client-area pointer `move`, `click`, `double_click`, `hold` and `drag` events (~12 ms cadence, merged and sorted with `--show-keys` when both are enabled) directly into `recording.json`. The sampler is observational and can miss a short click between polls. For confirmed clicks, use the DCC-CUA native input sidecar and `stagecut import-cua`. Both keyboard and pointer sampling pause whenever the selected window loses focus and ignore inputs already held when focus returns. A separate popup window may be absent from the selected client area.
- **Linux**: X11 (`x11rb`) root/window enumeration (`_NET_WM_NAME` / `WM_NAME` + `translate_coordinates`) and frame capture. Under headless CI, run under `xvfb-run -a`.
- **macOS**: Screen Recording permission check (`stagecut record --list --request-permission`) and CoreGraphics per-display (`CGDisplayCreateImage`) / per-window (`CGWindowListCreateImage`) capture for multi-monitor and Retina setups. Grant Screen Recording permission outside any App Sandbox for best results.

On Windows, opt in with `record --window WINDOW_ID --window-restore-ms 5000`
when the exact HWND may start hidden or briefly minimize. The budget is
1–30000 ms per interruption. Wait for `stagecut_ready` before relying on the
take. Read piped stdout and stderr concurrently. Save stderr as it arrives
so the last `stagecut_finalization` phase survives a timeout. Require exit 0,
`capture.outcome == "completed"` and `capture.media_verified == true` for a
complete take. Partial and interrupted files can be playable and still
have a nonzero exit code. Check `capture.stop_reason`, `capture.shutdown`,
`capture.warnings` and `capture.window_restore.gaps`.
Each interval reports missing time on the original clock. A player can hold
the last image there. Never claim those intervals as recorded actions.
An unresolved final gap is excluded from the video. Without the flag,
minimization still fails and the strict shutdown checks apply.

The Windows sampler tracks each mouse button independently. It scales system
drag and double-click thresholds into encoded pixels. A stationary press of
500 ms or longer counts as a hold. Once movement passes the drag threshold,
returning to the starting point still counts as a drag. `--show-keys` also
preserves the Ctrl/Alt/Shift state at the start of the gesture. A sampled
press shorter than the poll interval may be missed. Keep the window focused
and check the JSON before describing any gesture.

Native recording decouples capture and encoding onto separate threads and emits a steady constant-framerate (CFR) stream at the requested `--fps`, holding the latest observed frame when an event-driven source (such as a static WGC window) pauses updates. Inspect `capture.capture_mode`, `capture.effective_capture_fps`, `capture.duplicated_frames`, and `capture.warnings` in the recording report; if sandboxed or fallback capture is detected, guide the user to record outside the sandbox in an unlocked native desktop session for full framerate. Final screenplay exports render at a fixed fps.

## Browser CDP capture (`scripts/capture.mjs` + `stagecut encode-capture`)

1. Keep viewport width, height, and `deviceScaleFactor` constant throughout the capture.
2. The helper records mouse down, move, up and cancellation. Pass `captureModifiers: true` to `startCapture` to include the start modifiers. This is off by default. The encoder recognizes a stationary hold after 500 ms and pairs matching clicks within 350 ms and a five CSS pixel tolerance on each axis. It also accepts older click-only manifests. `capture.mjs` records `epochSeconds` on frames and events using one monotonic clock, plus `stopEpochSeconds` and client-space pointer coordinates. If `stop()` returns `truncated: true`, raise `maxFrames` for a longer take. Older relative-time manifests have no stop timestamp. The encoder holds their last observation for one output tick.
3. `stagecut encode-capture manifest.json -o recording.mp4 --fps 30 --json` samples timestamped PNGs onto a fixed FPS cadence (holding the last observed frame) and emits normalized event coordinates in adjacent `recording.json`:
   - `pixel_x = client_x * frame_width / viewport_width`
   - `pixel_y = client_y * frame_height / viewport_height`
4. Reference `recording.mp4` and normalized `events` directly inside `screenplay.json`.

## Offline DCC-CUA request timing

From the StageCut skill directory, run the [timing helper](../scripts/cua_timing.py)
with Python 3.10+ and a local serial mouse transport log.

```sh
python scripts/cua_timing.py events.jsonl --timing timing.json --geometry geometry.json
```

Both flags are optional. Each JSONL request needs `request.action` (click, move,
drag or snapshot), `status` (observed or failed), offset-aware `started_utc` and
`utc`, and nonnegative monotonic `elapsed` seconds. Optional bound and stopped
markers bracket one session. Invalid or overlapping requests stop the analysis.
Output contains aggregates and physical line ranges only. Keep source files private.

- Mouse start intervals include any intervening snapshots. Gaps run from one
  logged end to the next request start across **all** requests. UTC request
  spans plus gaps cover the window. The cause of a gap is unknown.
- Transport durations use `elapsed` and include work inside the transport
  handler such as dispatch, post-action delay, readback and image writes.
  `max_clock_difference_ms` compares each UTC span with its monotonic duration.
  Drag `duration_ms` is requested. Target execution and measured waits remain
  null. Frame cadence and video playback speed never enter the calculation.
- All attempts count. Validated mouse readbacks require observed status and
  `delivered: true`. A readback alone cannot establish the intended UI outcome.
  Percentiles use nearest rank in milliseconds. Empty percentiles are null.
- Timing metadata supplies `entire_log` and optionally `first_input_to_geometry`
  with inclusive 1-based `lines`, `start`, `end` and optional `methods` counts.
  Only explicitly `reviewed_identical_retries` count as reviewed retries. Each
  must match the preceding mouse request exactly (click or drag, skipping
  snapshots). Retry durations are a subset of mouse durations.
- Geometry supplies a later `measurement_utc` for comparison with each window
  end. This separate validation timestamp does not imply UI completion or a save.
