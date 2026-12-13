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
    "backdrop": {
      "source": { "kind": "desktop", "preset": "ocean" },
      "padding": 40, "radius": 16, "shadow": 0.4
    },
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
    "spotlights": [
      { "start_ms": 5500, "end_ms": 7200, "rect": { "x": 710, "y": 284, "width": 205, "height": 122 }, "dim": 0.28, "blur": 5, "feather": 48 }
    ],
    "redactions": [
      { "start_ms": 0, "end_ms": 14000, "rect": { "x": 10, "y": 10, "width": 220, "height": 32 }, "style": "blur", "strength": 14 }
    ],
    "style": {
      "cursor_style": "auto",
      "shortcut_style": "keycaps",
      "caption_position": "auto",
      "caption_theme": "auto",
      "caption_scale": 1.0
    }
  }
}
```

## Timing and output

- Omit `render` for a 1280×720 canvas at 30 fps, with footage centered at its original aspect ratio. For an explicit canvas, supply an even `render.width` and optionally an even `render.height`. Set `render.fit: true` to fit footage inside explicit dimensions.
- `edit.clips` use recording time. Camera keyframes, captions, highlights, redactions, graphics, and narration use edited story time. The example’s 2-second clip at `2×` contributes 1 second, so a source click at 7200 ms appears at story time 6200 ms.
- `recording.events` use `source_ms` and full recording pixels. Recorded `click`, `double_click`, and `drag` events automatically render expanding click ripples and drag trails unless `edit.style.reduced_motion` is true. Consecutive dense `move` events (<=110ms apart) follow a continuous 1:1 Catmull-Rom spline for smooth drags; sparse jumps use spring easing. Camera centers, highlight rectangles, spotlight rectangles and redaction rectangles also use full recording pixels. Camera keyframes interpolate with smooth ease-in-out S-curve motion and geometric zoom (`cubic-bezier(0.32, 0.0, 0.16, 1.0)`).
- `edit.style.caption_position` (`auto` default, `bottom`, or `top`; or per-caption `position`) avoids covering active spotlights/highlights by lifting overlapping captions to the top edge automatically. `edit.style.caption_theme` (`auto` default, `dark`, or `light`) adapts pill contrast to dark vs light underlying UI frames. `edit.style.caption_scale` (`0.6..=1.6`, default `1.0`) scales the proportional 16:9 adaptive font budget.
- `edit.cover.at_ms` selects the frame prepended to the export. A cover at 0 works for an opening fade. Use `stagecut frame` to export a separate still for a thumbnail.
- Set `edit.audio.source_track` to keep audio from one zero-based source track. Source audio requires contiguous clips at speed 1. Use `--narration` for timed audio cues with cuts or speed changes. MP4 encodes audio as AAC and WebM uses Opus. [Narration and graphics](narration-and-graphics.md)
- Validate with `stagecut validate screenplay.json --json` and inspect review frames before rendering. [Tool demo production](tool-demo-production.md)

## Desktop framing

Always include `edit.backdrop` by default for showcase and tutorial videos (`{"source":{"kind":"desktop","preset":"dusk"},"padding":36,"radius":16,"shadow":0.44}`). Omit `edit.backdrop` only when raw unframed footage is explicitly requested. StageCut fits the recording proportionally inside the padded canvas, reserving space for any chapter bar. Set `padding`, `radius` and `shadow` to zero to fill only the unused edges of a vertical or square export.

| `edit.backdrop.source` | Behavior |
| --- | --- |
| `{"kind":"desktop","preset":"ocean"}` | Built-in wallpaper. Other presets are `dusk` and `dawn`. |
| `{"kind":"image","path":"wallpaper.jpg"}` | Local image relative to the screenplay or an absolute path. Cropped from the center to cover the canvas. |
| `{"kind":"solid","color":"#102544"}` | Opaque fill. |
| `{"kind":"gradient","from":"#102544","to":"#16B9E6"}` | Diagonal gradient from top left to bottom right. |
| `{"kind":"video"}` | Current masked camera view, enlarged to cover the canvas. |

Set `blur` alongside `source` to soften the wallpaper. It defaults to 24 for video and 0 for still backgrounds. The ranges are 0–64 for blur, 0–300 for padding, 0–128 for radius and 0–1 for shadow opacity. Lengths scale with the shorter canvas edge relative to 720 px.

## Spotlights

Each entry in `edit.spotlights` needs a `rect` and a story interval from `start_ms` (inclusive) to `end_ms` (exclusive). Use `shape: "rounded_rect"` (default) for panels or `"ellipse"` for a subject. Set `follow_cursor: true` to center the rectangle on the rendered pointer. This requires a recorded pointer event in a retained clip.

- Use spotlights **sparingly** (2–4 key focal beats per 30–60s video) and pair bottom/edge targets with `camera` pan/zoom so the spotlighted panel sits cleanly in frame.
- `dim` removes a fraction of background brightness (0–1, default **0.32**). Recommended gentle range: `0.24–0.34`, or `0` with positive `blur` to defocus without darkening.
- `blur` (0–64, default 0; recommended `4–6`) and `feather` (0–256, default **48**) control background softness and the outer transition. Both scale with the shorter edge of the fitted recording relative to 720 px.
- `vignette` (0–1, default 0) darkens the corners progressively while protecting the focus area. Set `marker: true` on a smaller `edit.highlights` rectangle to sweep translucent yellow over a word and underline it. [Generate these tracks from a storyboard](storyboards.md).
- Overlapping intervals keep all visible focus areas clear and share the strongest active dim and blur. Cues fade in and out unless `edit.style.reduced_motion` is enabled. Graphics, captions, cursor cues and insets remain sharp.

## Hand cursor and shortcut display

Set `edit.style.cursor_style` to `arrow` (default), `hand`, or `auto` to switch to the pointing hand around each click. The fingertip remains on the event position while the finger flexes once for a `click` and twice for a `double_click`. Use verified pointer events and record without a baked cursor. Use `reduced_motion` to suppress press animation and ripples.

`edit.style.shortcut_style` accepts `pill` (default) or `keycaps`. The latter separates modifiers and keys and can show several held keys. The recording must declare its platform. For example, the following entries belong in `recording.events`.

```json
[
  { "type": "shortcut", "source_ms": 300, "key": "F", "modifiers": ["CTRL"] },
  { "type": "shortcut", "source_ms": 1800, "key": "W", "duration_ms": 700 },
  { "type": "shortcut", "source_ms": 2100, "key": "D", "duration_ms": 250 }
]
```

Omit `duration_ms` for a tap. Held intervals use recording time and follow trims and playback speed. On Windows, `stagecut record --window WINDOW_ID --show-keys --duration-ms 10000 -o ./raw.mp4` samples W/A/S/D, arrows, Space and Ctrl+F during capture. Copy the resulting sidecar's `recording` object into the screenplay. Sampling runs independently of encoding at about 8 ms intervals. Very short taps or scheduling delays may still cause missed presses. The option is off by default. Enable it only during an intended demonstration and stop before entering private text. The video continues in the background. Key sampling pauses whenever the target loses focus and ends any active holds. Keys already down when focus returns are ignored until released and pressed again.

## Redactions and local filters

**Use opaque masks for personal information or secrets.** Each `edit.redactions` entry takes a story interval and source `rect` just like a spotlight. Its optional `style` overrides `edit.style.redaction_style` for that region. Masks take effect immediately without fading.

| Style | Result | Optional `strength` |
| --- | --- | --- |
| `frosted` (default) | Opaque light panel independent of the covered pixels | Omit |
| `solid_black` | Opaque black fill | Omit |
| `blur` | Softens local details | Blur sigma, default 12 |
| `pixelate` | Replaces blocks with their average color | Approximate block width, default 16 |

Blur and pixelation retain information. Use them only for cosmetic softening. Strength is an integer from 4 to 128 in source pixels. Opaque masks take priority over overlapping filters before zoom, insets and video backdrops sample the source.

For `stagecut annotate`, the same `redactions` array accepts plain rectangles for frosted panels or styled masks without timing fields.

```json
{
  "redactions": [
    { "rect": { "x": 12, "y": 4, "width": 180, "height": 32 }, "style": "solid_black" },
    { "rect": { "x": 12, "y": 80, "width": 120, "height": 80 }, "style": "pixelate", "strength": 16 }
  ]
}
```
