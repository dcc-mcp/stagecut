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
- `recording.events` use `source_ms` and full recording pixels. Clicks pulse at their recorded positions. Dense moves use time-aware monotone cubic interpolation. Sparse travel follows a shallow arc with a smooth start and stop. Held drags use the actual sampled path. Camera centers, highlight rectangles, spotlight rectangles and redaction rectangles also use full recording pixels. Camera keyframes interpolate with smooth ease-in-out S-curve motion and geometric zoom (`cubic-bezier(0.32, 0.0, 0.16, 1.0)`).
- `edit.style.caption_position` (`auto` default, `bottom`, or `top`; or per-caption `position`) selects one edge per landscape caption using projected click, lens, highlight and spotlight bounds. `edit.style.caption_theme` (`auto` default, `dark`, or `light`) adapts pill contrast to dark vs light underlying UI frames. `edit.style.caption_scale` (`0.6..=1.6`, default `1.0`) scales the proportional 16:9 adaptive font budget.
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

- Start without dimming. For a hard-to-find local result, try a short hold after the camera settles. Keep both sides of a comparison, navigation or handoff legible. Review [recording direction](recording-director.md).
- `dim` removes a fraction of background brightness (0–1, default **0.32**). On bright light UIs (e.g. GitHub/docs webpages), StageCut automatically blends a refined cool-slate editorial veil with a subtle aperture rim instead of multiplying white into flat gray. The automatic selector (`auto-camera --spotlight`) uses `0.18` with `blur: 0`, `feather: 64`, and `vignette: 0.08`, and only activates on isolated details (`<= 35%` viewport area).
- `blur` (0–64, default 0) and `feather` (0–256, default **48**) control background softness and the outer transition. Both scale with the shorter edge of the fitted recording relative to 720 px.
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

Omit `duration_ms` for a tap. Held intervals use recording time and follow trims and playback speed. On Windows, `stagecut record --window WINDOW_ID --show-pointer --show-keys --duration-ms 10000 -o ./raw.mp4` samples pointer moves, clicks, double clicks, holds and drags in window client pixels (~12 ms cadence) alongside W/A/S/D, arrows, Space and Ctrl+F (~8 ms cadence) during capture. Copy the resulting sidecar's `recording` object into the screenplay. Both options are off by default. Enable them only during an intended demonstration and stop before entering private text. The video continues in the background. Both key and pointer sampling pause whenever the target loses focus and end/cancel active holds; keys or mouse buttons already down when focus returns are ignored until released and pressed again.

### Mouse gestures

Choose `left` (default), `middle`, `right`, `back` or `forward` for `button`.
Set `edit.style.mouse_badges` to true or bake with `auto-camera --mouse-badges`
to show the action. Use `shortcut_style: "keycaps"` for simultaneous keys.
Optional mouse modifiers are `ctrl`, `shift`, `alt` and `meta`. Set the
recording platform for platform-specific names.

| Event | Recording clock |
| --- | --- |
| `click` | `source_ms` is button down. |
| `double_click` | `source_ms` is the first press. Add a positive `interval_ms` and optional `second_position`. A legacy pair without timing uses a 120 ms playback gap. |
| `hold` | `source_ms` is button down. `duration_ms` gives the measured stationary hold. |
| `drag` | `press_ms` is button down, `source_ms` is release. Preserve intermediate `move` samples. Older recordings may have only a matching press-origin move. |

For example, this test sequence pauses, moves away, then returns to its origin.

~~~json
[
  {"type":"move","source_ms":300,"position":{"x":140,"y":80}},
  {"type":"move","source_ms":650,"position":{"x":140,"y":80}},
  {"type":"move","source_ms":980,"position":{"x":410,"y":250}},
  {"type":"drag","button":"middle","modifiers":["alt"],"press_ms":300,"source_ms":1300,
   "from":{"x":140,"y":80},"to":{"x":140,"y":80}}
]
~~~

The camera keeps the whole viewport for middle and right drags. Left drags
include intermediate positions when framing the stroke. Trimming a timed pair
down to one click keeps just that tap. Trims split holds and sampled drags at
clip boundaries. Keep original event times when changing clip speed.

## Redactions and local filters

**Use opaque masks for personal information or secrets.** Each `edit.redactions` entry takes a story interval and source `rect` just like a spotlight. Its optional `style` overrides `edit.style.redaction_style` for that region. Masks take effect immediately without fading.

| Style | Result | Optional `strength` |
| --- | --- | --- |
| `frosted` (default) | Opaque neutral-gray core with a soft, dimmed halo. The blur samples only the sanitized patch | Omit |
| `solid_black` | Opaque black fill | Omit |
| `blur` | Softens local details | Blur sigma, default 14 |
| `pixelate` | Replaces blocks with their average color | Approximate block width, default 16 |

Blur and pixelation retain information. Use them only for cosmetic softening. Strength is an integer from 4 to 128 in source pixels. Opaque masks take priority over overlapping filters before zoom, insets and video backdrops sample the source.

## GuideKit Annotations (`edit.guidekit`, `stagecut annotate`, `stagecut guidekit`)

StageCut embeds the full 22-mark GuideKit annotation engine natively:

- **Screenplay video cues (`edit.guidekit`)**: timed cues (`start_ms`, `end_ms`, `ink_style: "hand" | "clean"`, `theme: "light" | "dark"`, `animate_pen: true`, `marks: [...]`) track camera pan/zoom automatically. Supports all 22 marks: `circle` (with optional 3D `perspective_tilt`), `arrow` (solid notched dart, hand-drawn open-V, or 3D `elevation`), `underline` (colored tapered hand stroke), `note` (card or borderless `appearance: "margin"` with `badge_number` `①..⑳`), `marquee` (rect/lasso marching ants + 8 handles + `W×H` pill), `brush` (`felt_pen` Copic bristles, `chisel_highlighter` 30° non-darkening MSAA pass, `eraser`), `box3d` (3D perspective cage + RGB X/Y/Z triad), `status_pill` (`working` 3.6s shimmer / `pause_confirm` countdown / `notice`), `whiteboard`, `reply`, `callout`, `platter`, `spotlight`, `pointer`, `ripple`, `rect`, `line`, `arc`, `text` (`align`), `gesture`, `freehand`, `polyline`.
- **Static annotated PNGs (`stagecut annotate`)**: pass `marks`, `ink_style`, and `theme` inside `annotations.json` to render any GuideKit mark directly onto screenshots.
- **Discovery & Web SDK (`stagecut guidekit`)**: run `stagecut guidekit capabilities|schema|tools --json`, or `stagecut guidekit web-sdk --out <dir> --json` to extract the embedded `@guidekit/sdk` (`dom.mjs` + `canvas.mjs`) and `web_annotate.mjs` real-webpage recorder. See [Web annotation walkthrough](web-annotation-walkthrough.md).


**Coordinate space:** single-source renders interpret redaction rectangles in full recording pixels (see Timing and output above). Multi-scene renders (`edit.scenes` / `edit.sources`) instead interpret redaction rectangles in **output-canvas pixels** because the mask is applied to the final composited frame. Express multi-scene `edit.redactions` in the same canvas as `render.width`/`render.height` (the `redaction_out_of_bounds` lint checks these bounds), and remember to scale a source-space rect by the clip's on-screen size. Opaque masks are restored after graphics, cards, and captions so a graphic's own sensitive text cannot reappear over the mask; verify the cover and outro frames too.

For `stagecut annotate`, the same `redactions` array accepts plain rectangles for frosted panels or styled masks without timing fields.

## Extended v0.5+ Capabilities (Multi-Scene, Terminal, Cards, Vlog, Social, Audio)

- **Social & Platform Presets (`render.preset`)**: `"youtube"` (`1920×1080`), `"douyin"` / `"tiktok"` / `"shorts"` (`1080×1920`), `"square"` (`1080×1080`), `"pr"` (`1280×720`). Omit `render.width` and `render.height` to inherit preset dimensions. Optional `render.loop_crossfade_ms` creates seamless loop tails for `.gif` exports.
- **Adaptive & Styled Captions (`edit.style`)**:
  - `caption_position`: `"bottom"` (default), `"top"`, or `"auto"` (lifts above bottom spotlights/insets on 16:9 and clears the bottom 22% Douyin/TikTok UI zone on 9:16).
  - `caption_theme`: `"dark"`, `"light"`, or `"auto"` (samples local luma behind the pill).
  - `caption_style`: `"pill"` (default), `"karaoke"` (progressive token highlight), or `"bold_pop"` (high-contrast centered outlined captions for 9:16 social shorts).
  - `caption_scale` (`0.6..=1.8`), `font_path` (custom TTF/OTF prepended to embedded DejaVu Sans + system CJK fallback). Explicit `\n` breaks in `Caption.text` are preserved for bilingual stacked captions (e.g. `"打开插件面板\nOpen the plugin panel"`).
- **2.5D Perspective Tilt & Motion Blur**:
  - `Camera` keyframes accept `tilt_x`, `tilt_y` (`-15..=15` degrees) and `perspective` (`300..=10000` px).
  - `edit.style.motion_blur` (`0.0..=1.0`) enables velocity-driven cursor trail and camera pan/zoom blur.
- **Window Chrome (`edit.backdrop.chrome`)**: `{"kind":"macos","title":"..."}`, `{"kind":"browser","url":"..."}`, `{"kind":"terminal","title":"..."}`, or `{"kind":"phone"}`, paired with `chrome_theme: "dark" | "light"`.
- **Step Badges & Callout Arrows (`edit.highlights`)**: Add `step` (`1..99`) for a numbered circle badge and `arrow` (`"auto"`, `"top_left"`, `"top_right"`, `"bottom_left"`, `"bottom_right"`) for a curved Bezier pointer arrow.
- **Color Grading (`edit.color` or per-scene `color`)**: `preset` (`"cinematic_teal_orange"`, `"warm_sunset"`, `"fuji_film"`, `"vivid_pop"`, `"moody_dark"`, `"bw_film"`, `"none"`) plus `exposure`, `contrast`, `saturation`, `temperature`, `vignette`, and `grain`.
- **Fades & Transitions**: `edit.fade_in_ms` / `edit.fade_out_ms`, `edit.clip_transitions` (`after_clip`, `kind`, `duration_ms`), and `transition_in` on `edit.scenes` supporting `crossfade`, `dip_to_black`, `slide_left`, `slide_right`, `slide_up`, `slide_down`, `whip_pan`, and `zoom_through`.
- **Multi-Scene Timeline (`edit.sources` + `edit.scenes`)**: Mix `clip` (with `fit_mode: "contain" | "cover" | "blur_fill"`, `ken_burns`, `speed_ramp`, `audio_gain`), `image` (photo with `ken_burns`), `card` (`title_card`, `outro_card`, `lower_third`, `vlog_stamp`, `code_card`, `diff_card`), `terminal` (`.cast` v2 or declarative `script` with 5 themes + `redact_patterns`), `compare` (`side_by_side` or animated `wipe_slider` Before/After), and `diagram` (`flow`, `sequence`, `orbit`, `stats`, `timeline` animated knowledge/architecture visuals with `midnight` / `cosmos` / `blueprint` / `paper` themes + micro-zoom). Every scene also accepts optional `voiceover` text for Audio-First `stagecut narrate` synthesis & automatic duration expansion.
- **Director Style Presets (`stagecut preset`)**: Built-in coordinated palettes/themes (`tech_dark`, `kurzgesagt_cosmos`, `apple_clean`, `cyber_terminal`, `cinematic_vlog`, `douyin_viral`, `vibe_poster`).
- **Vibe Motion Post-Processing (`scene.vibe` on `clip`, `image`, `diagram`)**: `float_3d` (2.5D tilt drift), `beat_pulse` + `bpm` (beat-locked zoom thump), `light_leak`, `chromatic_aberration`, `particles` (`dust` / `stars` / `embers` / `snow`), and `kinetic_title` (`word_pop` / `slide_up` / `glitch_split` / `type_reveal`). See [Vibe Motion](vibe-motion.md).
- **Automated TTS Narration (`stagecut narrate`)**: Synthesizes per-scene `voiceover` or `edit.captions` via neural Edge TTS (`edge-tts` / `uvx edge-tts`) or offline `SystemTts`, auto-expands scene durations to fit spoken audio, syncs `edit.captions`, and outputs standard `Narration` v1 + `.srt` tracks.
- **Timed Overlay Cards (`edit.cards`)**: Overlay `lower_third`, `vlog_stamp`, `code_card`, or `diff_card` at `[start_ms, end_ms]` over any recording or scene.
- **Auto-Camera** uses `edit.camera_auto` when the explicit camera is empty. The planner frames clicks and sampled left drags, falls back to highlights and joins close shots without a reset. See [recording direction](recording-director.md) for `edit.magnifiers`, `edit.style.cursor_idle_ms`, `readout` cards and external focus tracks.
- **Scene cameras** use optional source-pixel `crop` and flat, scene-local `camera` arrays on clip scenes. A compare source may set `play: true` to advance from `at_ms` with the scene clock, plus `crop` and `fit_mode`. Default sources hold a frame.
- **Procedural SFX & Ducked BGM (`edit.sound`)**: Configure `sfx: {"clicks":true,"keystrokes":true,"transitions":true,"gain":0.45}` and `bgm: {"path":"music.mp3","gain":0.4,"duck_db":-14.0,"loop_audio":true,"fade_in_ms":300,"fade_out_ms":500}` (automatically ducks BGM during `--narration` speech).


```json
{
  "redactions": [
    { "rect": { "x": 12, "y": 4, "width": 180, "height": 32 }, "style": "solid_black" },
    { "rect": { "x": 12, "y": 80, "width": 120, "height": 80 }, "style": "pixelate", "strength": 16 }
  ]
}
```


## Multi-scene effects and delivery

See [delivery and templates](delivery.md) for the canvas coordinate contract, 3D LUT wipe, per-platform sound, NLE handoff timing, and template loading. In addition to crossfade, dip_to_black, slide_left/right/up/down, whip_pan and zoom_through, incoming scenes and clip transitions accept wipe_left, wipe_right, wipe_up, wipe_down, diagonal_wipe, iris_open, iris_close, barn_doors, blinds and dip_to_white. Transition intervals are 50–3000 ms. An incoming scene reveals over the frozen last sample of the outgoing shot without shortening the story.
