# From marked screenshots to a recorded walkthrough

A storyboard describes the viewer's intended focus. Keep it separate from evidence of what the operator actually did.

1. Place full-frame reference screenshots next to a board JSON file. Use a single connected arrow or rectangle in a distinctive color per shot. The default pen is red. For other colors specify `color` as `#RRGGBB`. Use one shot per interval in edited story time.
2. Run `stagecut storyboard board.json --json` before capture. Check each proposed center and rectangle against the marked screenshot. The optional `action` is a note for the operator. No mouse or keyboard actions run from this command.
3. Bind the actual window through the project DCC-CUA route. Use a fresh observation to find the matching control, perform the requested action, verify its response and capture that result. Recheck after a menu opens, a window changes or a camera moves. On a shared desktop, prefer background semantic actions and exact-window capture. A coordinate from a reference image alone cannot establish the identity of a live control.
4. Keep the actual recording and event times. Adjust shot intervals to match the final edit. For words in the recording, omit `image` and apply the board with a screenplay. The command reads the source frame corresponding to the middle of the edited shot.
5. Save beside the original screenplay, then inspect each focus area with `stagecut frame`. Never label a series of action readbacks as uninterrupted footage.

```json
{
  "dimensions": { "width": 1280, "height": 720 },
  "shots": [
    {
      "start_ms": 500, "end_ms": 2400, "image": "open.png",
      "target": { "kind": "arrow", "color": "#ff3030" },
      "action": "Open the dropdown", "zoom": 1.45, "padding": 68
    },
    {
      "start_ms": 2600, "end_ms": 5000, "image": "menu.png",
      "target": { "kind": "box" },
      "action": "Select the marked option"
    },
    {
      "start_ms": 5500, "end_ms": 8000, "image": "results.png",
      "target": {
        "kind": "keyword", "text": "Blender", "occurrence": 1,
        "region": { "x": 40, "y": 180, "width": 820, "height": 240 }
      },
      "focus": { "x": 20, "y": 160, "width": 900, "height": 300 }
    }
  ]
}
```

```bash
stagecut storyboard board.json --json
stagecut storyboard board.json --screenplay base.json -o tutorial.json --json
stagecut validate tutorial.json --json
stagecut frame tutorial.json --at-ms 6300 -o ./review.png
stagecut render tutorial.json -o ./tutorial.mp4
```

- `dimensions` must match the full recording. References may be scaled copies of that layout. Cropped images, rearranged controls and changed scroll positions need new references. Coordinates in `region`, `focus` and `rect` use full recording pixels.
- `arrow` estimates the head from the wider end of a stroke. `box` finds a rectangular outline. Missing or ambiguous marks fail with the shot index. For busy screenshots use a distinct pen or `"target":{"kind":"rect","rect":{"x":40,"y":50,"width":180,"height":52}}`.
- `keyword` uses local Windows OCR. Matching ignores case, spaces and punctuation within a line. Occurrences start at one. Limit `region` to avoid selecting a word in the browser Find field. Recognition is sampled once per shot. Use a new shot when text moves. Other platforms support the geometric targets.
- A word gets a yellow marker. A geometric target gets an outline. Dimming is off by default. Set `"spotlight": true` on an individual shot only when the marker alone is insufficient. Use `padding` (default 32) to expand the spotlight or `focus` to keep a larger enclosing panel sharp. A shot with `zoom` eases in, holds, then returns to the original view. Remove shot zooms to retain a preexisting camera track.
- The output preserves the base recording, events, redactions and other layers. Compare the cover, the first and last active frame of each mask, and any insets before sharing.
