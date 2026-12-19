# Tool / UI Walkthrough Archetype (20–60 s)

Use for step-by-step tutorials, feature explanations, or multi-panel desktop/browser/DCC workflows.

## Anti-Robotic Capture & Pacing
- Wait for UI stabilization before the first action; leave 500–800 ms opening hold.
- Pause 300–500 ms before clicking so `cursor_style: "auto"` transitions cleanly into a pointing hand.
- Review [automatic camera and detail lens options](../recording-director.md). Run `stagecut auto-camera raw.json --dry-run --json`, then `stagecut auto-camera raw.json -o screenplay.json --zoom 1.5 --cursor-idle-ms 850`. Add `--trim-idle` only for silent waiting spans where real-time motion is unimportant.
- Hold 1.5–2.5 s on every verified outcome before zooming out or fading out.

## Clarity Primitives
- Use `edit.highlights` with `step: 1`, `step: 2`, ... and `arrow: "auto"` so viewers see exact sequence order and which control is referenced.
- Keep both the action and its result readable. Start with zero spotlights. Use `caption_position: "auto"` and verify the whole line stays clear of controls.
- When zooming into a side panel while an output viewport updates elsewhere, add an `edit.insets` live PiP window.
- Use `edit.sound.sfx` (`clicks: true`, `keystrokes: true`, `transitions: true`, `gain: 0.35`) for crisp tactile feedback.
