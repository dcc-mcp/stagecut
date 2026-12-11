# StageCut Screenplay JSON Contract

Run `stagecut schema --json` for the authoritative JSON Schema. This example assumes
`raw.mp4` is a recording of at least 15 seconds and 1280×720. Replace the example
events with verified input from your own recording.

```json
{
  "version": 1,
  "recording": {
    "path": "raw.mp4",
    "platform": "windows",
    "dimensions": { "width": 1280, "height": 720 },
    "events": [
      { "type": "shortcut", "source_ms": 1600, "key": "K", "modifiers": ["CTRL"] },
      { "type": "click", "source_ms": 7200, "position": { "x": 810, "y": 345 } }
    ]
  },
  "edit": {
    "clips": [
      { "start_ms": 0, "end_ms": 4000 },
      { "start_ms": 4000, "end_ms": 6000, "speed": 2.0 },
      { "start_ms": 6000, "end_ms": 15000 }
    ],
    "cover": { "at_ms": 0 },
    "camera": [
      { "at_ms": 0, "zoom": 1.0, "center": { "x": 640, "y": 360 } },
      { "at_ms": 5350, "zoom": 1.35, "center": { "x": 780, "y": 340 } },
      { "at_ms": 7100, "zoom": 1.35, "center": { "x": 780, "y": 340 } },
      { "at_ms": 8100, "zoom": 1.0, "center": { "x": 640, "y": 360 } }
    ],
    "captions": [
      { "start_ms": 1200, "end_ms": 3200, "text": "Open the command palette with Ctrl+K." },
      { "start_ms": 5700, "end_ms": 7950, "text": "Select Validate to check the package." },
      { "start_ms": 8100, "end_ms": 12000, "text": "Validation passed. The package is ready." }
    ],
    "chapters": [
      { "start_ms": 0, "end_ms": 5500, "title": "Open Command Palette" },
      { "start_ms": 5500, "end_ms": 8000, "title": "Validate Package" },
      { "start_ms": 8000, "end_ms": 14000, "title": "Verified Result" }
    ],
    "highlights": [
      { "start_ms": 5700, "end_ms": 7000, "rect": { "x": 740, "y": 315, "width": 145, "height": 60 }, "label": "Click Validate" }
    ],
    "redactions": [
      { "start_ms": 0, "end_ms": 14000, "rect": { "x": 10, "y": 10, "width": 220, "height": 32 } }
    ]
  }
}
```

## Timing and output

- Omit `render` for a 1280×720 canvas at 24 fps, with footage centered at its original aspect ratio. For an explicit canvas, supply an even `render.width` and optionally an even `render.height`. The frame rate defaults to 24. Set `render.fit: true` to fit footage inside explicit dimensions.
- `edit.clips` use recording time. Camera keyframes, captions, highlights, redactions, graphics, and narration use edited story time. The example’s 2-second clip at `2×` contributes 1 second, so a source click at 7200 ms appears at story time 6200 ms.
- `recording.events` use `source_ms` and full recording pixels. Recorded `click`, `double_click`, and `drag` events automatically render expanding click ripples and drag trails unless `edit.style.reduced_motion` is true. Camera centers, highlight rectangles, and redaction rectangles also use full recording pixels. `edit.highlights` entries accept an optional short `label` rendered as a callout pill beside the box (ignored on `redactions`). `edit.style.redaction_style` defaults to `"frosted"` (translucent frosted-white blur privacy mask) and also supports `"solid_black"`. `edit.graphics` use output canvas pixels.
- `edit.cover.at_ms` selects the frame prepended to the export. A cover at 0 works for an opening fade. Use `stagecut frame` to export a separate still for a thumbnail.
- Set `edit.audio.source_track` to keep audio from one zero-based source track. Source audio requires contiguous clips at speed 1. Use `--narration` for timed audio cues with cuts or speed changes. MP4 encodes audio as AAC and WebM uses Opus. [Narration and graphics](narration-and-graphics.md)
- Validate with `stagecut validate screenplay.json --json` and inspect review frames before rendering. [Tool demo production](tool-demo-production.md)
