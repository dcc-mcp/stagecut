# DCC Host Capture Recipes

## Framing guidelines by host

- **Maya / Blender / 3ds Max**: Maximize the primary shaded/rendered 3D viewport or keep a clean 70/30 split with Outliner / Properties. Apply a `privacy` mask over the OS title bar if it displays a local user directory path.
- **Houdini**: Zoom `1.4x`–`1.7x` briefly on the SOP/LOP network pane when adding or wiring nodes, then zoom back to `1.0x` on the Solaris / Scene View.
- **Unreal Engine**: Use clean Game View (`G`) for final hero beats; avoid capturing personal Fab/Epic account indicators.
- **Photoshop / Nuke**: Show layer/node changes clearly with `highlights` around the updated panel and capture matched Before / After PNGs (`stagecut screenshot` + `stagecut annotate`) for pixel-level inspection.

## Pairing with OBS or DCC Buddy

- When a showcase needs multi-source compositing (e.g., side-by-side Maya + Chrome webview + `dcc-buddy` overlay), record raw footage via `dcc-mcp-obs` and feed the resulting `.mkv` / `.mp4` / `.webm` directly into `stagecut` as `recording.path` for declarative trimming, camera zoom, captions, and MP4 sharing or VP9 WebM PR delivery.
