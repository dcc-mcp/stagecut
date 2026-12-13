# Tool / UI Walkthrough Archetype (20–60 s)

Use for step-by-step tutorials, feature explanations, or multi-panel desktop/browser/DCC workflows.

## Anti-Robotic Capture & Pacing
- Wait for UI stabilization before the first action; leave 500–800 ms opening hold.
- Pause 300–500 ms before clicking so `cursor_style: "auto"` transitions cleanly into a pointing hand.
- Use `stagecut auto-camera raw-screenplay.json -o screenplay.json --zoom 1.5 --trim-idle` to cluster clicks into smooth zoom holds and accelerate long waiting spans automatically.
- Hold 1.5–2.5 s on every verified outcome before zooming out or fading out.

## Clarity Primitives
- Use `edit.highlights` with `step: 1`, `step: 2`, ... and `arrow: "auto"` so viewers see exact sequence order and which control is referenced.
- Pair `edit.spotlights` (`dim: 0.28–0.38`, `blur: 5`, `feather: 48`) with `edit.style.caption_position: "auto"` and `caption_theme: "auto"`.
- When zooming into a side panel while an output viewport updates elsewhere, add an `edit.insets` live PiP window.
- Use `edit.sound.sfx` (`clicks: true`, `keystrokes: true`, `transitions: true`, `gain: 0.35`) for crisp tactile feedback.
