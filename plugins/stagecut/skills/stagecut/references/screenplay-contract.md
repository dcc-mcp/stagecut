# StageCut Screenplay JSON Contract

Run `stagecut schema --json` for the authoritative draft 2020-12 JSON Schema.

## Top-level structure

```json
{
  "version": 1,
  "render": { "width": 1280, "height": 720, "fps": 30 },
  "recording": {
    "path": "/abs/path/raw.mp4",
    "platform": "windows",
    "events": []
  },
  "clips": [
    { "id": "intro", "start_ms": 500, "end_ms": 4500, "speed": 1.0 },
    { "id": "build", "start_ms": 4500, "end_ms": 10500, "speed": 2.5 },
    { "id": "result", "start_ms": 10500, "end_ms": 15000, "speed": 1.0 }
  ],
  "cover": { "at_ms": 12000 },
  "camera": [
    { "at_ms": 1200, "zoom": 1.5, "center": { "x": 640, "y": 360 }, "duration_ms": 500 }
  ],
  "captions": [
    { "start_ms": 200, "end_ms": 3800, "text": "Open the settings panel" }
  ],
  "highlights": [
    { "start_ms": 1400, "end_ms": 3400, "rect": { "x": 420, "y": 240, "width": 260, "height": 90 } }
  ],
  "shortcuts": [
    { "at_ms": 1300, "keys": ["Cmd", "K"], "duration_ms": 1100 }
  ],
  "privacy": [
    { "rect": { "x": 10, "y": 10, "width": 220, "height": 32 } }
  ]
}
```

## Key rules

- Omit `render` for a 1280×720 canvas at 24 fps, with footage centered at its original aspect ratio.
- When supplying `render`, set the canvas width. `fps` defaults to 24. Set `fit: true` to fit footage within explicit dimensions.
- `render.width` and `render.height` must be even integers (`yuv420p` requirement).
- `recording.events` timestamps use `source_ms` from frame 0 and full decoded frame pixel coordinates.
- `cover.at_ms` selects the story frame encoded as frame 0 without shifting story timestamps.
- Audio passthrough/Opus trimming applies automatically to a single speed-1x clip when the source has an audio track.
- Always preview 2–4 timestamps via `stagecut frame screenplay.json --at-ms <ms> -o review.png` before running `stagecut render`.

For image and animation layers, see [narration and graphics](narration-and-graphics.md). Use the live schema to check `edit.graphics`.
