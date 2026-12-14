# Recorders, Coordinates & Event Timing

## Native host recording (`stagecut record`)

- **Windows** uses Windows Graphics Capture (WGC) and Direct3D 11 for both `--window` (`CreateForWindow`) and per-display `--screen` (`CreateForMonitor`, isolating multi-monitor refresh rates and DPI scaling). When hardware D3D11 device creation fails, WGC automatically falls back to WARP software rendering (`wgc-warp`). If WGC itself is unavailable, `--screen` falls back to cached GDI (`gdi-cached`) while `--window` returns an error without substituting desktop pixels. Screen IDs are `"0"`, `"1"`, etc. Window IDs are decimal `HWND` strings. Window capture runs directly against the selected `HWND` via `CreateForWindow`, so benign `1×1` `WS_EX_TOPMOST` helper windows overlapping `(0,0)` do not occlude the WGC capture texture (and recording directly via `stagecut record --window` does not require `DCC_CUA_RECORDING_OUTPUT_ROOT`). Keep the target window restored and maintain its size. For Electron / Chromium / WebView2 windows whose compositor suspends while occluded behind other windows (causing `stagecut screenshot` to warn of a uniform/blank frame), activate the window (`dcc-cua` `snapshot` with `activate_before: true`) before capturing. If the capture backend cannot bind to the selected window, StageCut returns an error without falling back to desktop pixels. Pass `--show-pointer` on Windows `--window` captures to sample client-area pointer `move`, `click`, `double_click`, and `drag` events (~12 ms cadence, merged and sorted with `--show-keys` when both are enabled) directly into `recording.json`. Both keyboard and pointer sampling pause whenever the selected window loses focus and ignore inputs already held when focus returns. A separate popup window may be absent from the selected client area.
- **Linux**: X11 (`x11rb`) root/window enumeration (`_NET_WM_NAME` / `WM_NAME` + `translate_coordinates`) and frame capture. Under headless CI, run under `xvfb-run -a`.
- **macOS**: Screen Recording permission check (`stagecut record --list --request-permission`) and CoreGraphics per-display (`CGDisplayCreateImage`) / per-window (`CGWindowListCreateImage`) capture for multi-monitor and Retina setups. Grant Screen Recording permission outside any App Sandbox for best results.

Native recording decouples capture and encoding onto separate threads and emits a steady constant-framerate (CFR) stream at the requested `--fps`, holding the latest observed frame when an event-driven source (such as a static WGC window) pauses updates. Inspect `capture.capture_mode`, `capture.effective_capture_fps`, `capture.duplicated_frames`, and `capture.warnings` in the recording report; if sandboxed or fallback capture is detected, guide the user to record outside the sandbox in an unlocked native desktop session for full framerate. Final screenplay exports render at a fixed fps.

## Browser CDP capture (`scripts/capture.mjs` + `stagecut encode-capture`)

1. Keep viewport width, height, and `deviceScaleFactor` constant throughout the capture.
2. `capture.mjs` records monotonic `timeMs` relative to capture start and client-space pointer `(x, y)` coordinates.
3. `stagecut encode-capture manifest.json -o recording.mp4 --fps 30 --json` samples timestamped PNGs onto a fixed FPS cadence (holding the last observed frame) and emits normalized event coordinates in adjacent `recording.json`:
   - `pixel_x = client_x * deviceScaleFactor`
   - `pixel_y = client_y * deviceScaleFactor`
4. Reference `recording.mp4` and normalized `events` directly inside `screenplay.json`.
