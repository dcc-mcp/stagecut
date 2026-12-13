# Before / After Comparison Archetype (5–20 s)

Use when comparing two states, renders, models, themes, or UI layouts.

## Choose Static vs Animated
- **Static image pair**: `stagecut annotate` or `Scene::Compare` (`mode: "side_by_side"`).
- **Dynamic sweep or video comparison**: `Scene::Compare` with `mode: "wipe_slider"` (`sweep_ms: 3600`), allowing Before (`raw` / `old`) and After (`backdrop` + `spotlight` + `color` / `new`) to be compared cleanly at identical framing.

## Rules
- Keep both sides aligned in aspect ratio and scale so the wipe line reveals true pixel differences without shifting geometry.
- Label both corners concisely (e.g., `"Before · Raw"` and `"After · Studio + Spotlight"`).
- Verify both left-most and right-most sweep positions in `stagecut review-sheet`.
