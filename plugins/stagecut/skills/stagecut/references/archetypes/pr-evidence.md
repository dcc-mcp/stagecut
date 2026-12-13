# PR / MR Evidence Archetype (10–25 s)

Use when summarizing a pull request or merge request for reviewers.

## Context Grounding First
1. Inspect `git diff` / PR description to identify the exact behavior change and visible verification artifact.
2. Never add filler intro cards longer than 1.5 s—reviewers want immediate proof of what changed.

## Visual Patterns
- **Code / Config Change + Outcome**: Open briefly with a concise `DiffCard` (3–8 changed lines, `reveal_ms: 900`), then transition (`crossfade`, 250 ms) into the live recording showing the action and verified result.
- **Visual / Layout / Styling Fix**: Use `Scene::Compare` with `mode: "wipe_slider"` (animated divider sweeping across Before and After) or `mode: "side_by_side"` so reviewers immediately see the exact delta.
- **Error-Path Fix**: Show the failing input/error briefly, the corrective step, and a 1.5–2.5 s hold on the passing result.

## Mandatory Hygiene
- Run `stagecut lint screenplay.json --json` to catch fast captions, short holds, or leaked tokens/paths.
- Inspect `stagecut review-sheet screenplay.json -o review.png --json` before attaching to the PR.
- Export `.mp4` for GitHub inline playback or `.webm` when explicit VP9 evidence is requested.
