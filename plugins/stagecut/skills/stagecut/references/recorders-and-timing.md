# Recorders, Coordinates & Event Timing

## Native host recording (`stagecut record`)

- **Windows**: DPI-aware Win32 enumeration (`EnumDisplayMonitors`, `EnumWindows`, `DWMWA_CLOAKED`) + GDI `BitBlt`/`GetDIBits` capture into VP9 WebM. Screen IDs are `"0"`, `"1"`, ...; window IDs are decimal `HWND` strings.
- **Linux**: X11 (`x11rb`) root/window enumeration (`_NET_WM_NAME` / `WM_NAME` + `translate_coordinates`) and frame capture. Under headless CI, run under `xvfb-run -a`.
- **macOS**: Screen Recording permission check (`stagecut record --list --request-permission`), CoreGraphics capture, and optional `--system-audio` Opus mixing.

## Windows narrated window recording

`stagecut record --window HWND --duration-ms 30000 --fps 20 --microphone --input-events -o raw.webm --json`
records the default Windows input device as mono Opus. To choose an input,
run `stagecut record --list-microphones --json` and pass `--microphone="DEVICE"`.
Use a visible, unobstructed target for the GDI window recorder.
The recording report counts samples supplied by the device and samples padded
with silence in `capture.microphone`, both at the encoded 48 kHz rate.

StageCut timestamps button presses and Ctrl editing shortcuts from the foreground
target on the video clock. It includes Shift variants of A, C, F, N, O, P, S, V, X,
Y and Z. Plain typing is omitted. Use the adjacent JSON's `recording` object in
the screenplay and select `edit.audio.source_track: 0` to retain the microphone. Use
contiguous speed-1 clips for sound. For bilingual captions, pass the same
`--font` file with the required glyphs to `stagecut frame` and `stagecut render`.

## Browser CDP capture (`scripts/capture.mjs` + `stagecut encode-capture`)

1. Keep viewport width, height, and `deviceScaleFactor` constant throughout the capture.
2. `capture.mjs` records monotonic `timeMs` relative to capture start and client-space pointer `(x, y)` coordinates.
3. `stagecut encode-capture manifest.json -o recording.webm --fps 24 --json` samples timestamped PNGs onto a fixed FPS cadence (holding the last observed frame) and emits normalized event coordinates in adjacent `recording.json`:
   - `pixel_x = client_x * deviceScaleFactor`
   - `pixel_y = client_y * deviceScaleFactor`
4. Reference `recording.webm` and normalized `events` directly inside `screenplay.json`.
