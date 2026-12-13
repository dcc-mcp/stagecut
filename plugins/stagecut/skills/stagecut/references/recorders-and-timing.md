# Recorders, Coordinates & Event Timing

## Native host recording (`stagecut record`)

- **Windows** uses Windows Graphics Capture and Direct3D 11 for `--window` and GDI for `--screen`. Screen IDs are `"0"`, `"1"`, etc. Window IDs are decimal `HWND` strings. Window capture runs directly against the selected `HWND` via `CreateForWindow`, so benign `1×1` `WS_EX_TOPMOST` helper windows overlapping `(0,0)` do not occlude the WGC capture texture (and recording directly via `stagecut record --window` does not require `DCC_CUA_RECORDING_OUTPUT_ROOT`). Keep the target window restored and maintain its size. For Electron / Chromium / WebView2 windows whose compositor suspends while occluded behind other windows (causing `stagecut screenshot` to warn of a uniform/blank frame), activate the window (`dcc-cua` `snapshot` with `activate_before: true`) before capturing. If the capture backend cannot bind to the selected window, StageCut returns an error without falling back to desktop pixels. Keyboard sampling pauses when the selected window loses focus. A separate popup window may be absent from the selected client area.
- **Linux**: X11 (`x11rb`) root/window enumeration (`_NET_WM_NAME` / `WM_NAME` + `translate_coordinates`) and frame capture. Under headless CI, run under `xvfb-run -a`.
- **macOS**: Screen Recording permission check (`stagecut record --list --request-permission`), CoreGraphics capture, and optional `--system-audio`.

Native recording uses the requested fps as a time base. If the window is static or capture falls behind, the preceding frame stays visible until the next observed frame. Use the reported duration and event timestamps for editing. Dividing the encoded frame count by the requested fps can underestimate the duration. Final screenplay exports still render at a fixed fps.

## Browser CDP capture (`scripts/capture.mjs` + `stagecut encode-capture`)

1. Keep viewport width, height, and `deviceScaleFactor` constant throughout the capture.
2. `capture.mjs` records monotonic `timeMs` relative to capture start and client-space pointer `(x, y)` coordinates.
3. `stagecut encode-capture manifest.json -o recording.mp4 --fps 30 --json` samples timestamped PNGs onto a fixed FPS cadence (holding the last observed frame) and emits normalized event coordinates in adjacent `recording.json`:
   - `pixel_x = client_x * deviceScaleFactor`
   - `pixel_y = client_y * deviceScaleFactor`
4. Reference `recording.mp4` and normalized `events` directly inside `screenplay.json`.
