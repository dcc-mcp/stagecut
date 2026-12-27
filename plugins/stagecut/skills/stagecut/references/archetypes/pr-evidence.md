# PR / MR Evidence Archetype (10–25 s)

Use when summarizing a pull request or merge request for reviewers.

## Context Grounding First
1. Inspect the PR diff, identify the exact baseline/candidate and one behavior to demonstrate. Find and run the documented build/start command in an authorized disposable environment; confirm the running revision or binary version. If the software cannot be located or launched after checking the available environment and repository instructions, ask the user for the missing executable, command/script or environment. Do not fabricate a demonstration.
2. Record actual execution and independent readback: real application/DCC viewport, or real CLI/SDK invocation and output. Use identical input and comparable settings for before/after; a newly introduced feature may show the real result alone. Brief explanatory captions or diff cards support the recording; no text-card-only videos, staged terminal output, replayed screenshots or animated metric charts as PR evidence.
3. Never add filler intro cards longer than 1.5 s—reviewers want immediate proof of what changed. If no runnable behavior is demonstrable, return a written summary and the specific prerequisite or limitation, not a substitute video.

## Visual Patterns
- **Code / Config Change + Outcome**: Open on the actual operation and verified result. An optional brief `DiffCard` (3–8 changed lines) may contextualize the live recording, but must not replace it.
- **Visual / Layout / Styling Fix**: Use `Scene::Compare` with `mode: "wipe_slider"` (animated divider sweeping across Before and After) or `mode: "side_by_side"` so reviewers immediately see the exact delta.
- **Error-Path Fix**: Show the failing input/error briefly, the corrective step, and a 1.5–2.5 s hold on the passing result.

## Mandatory Hygiene
- Run `stagecut lint screenplay.json --json` to catch fast captions, short holds, or leaked tokens/paths.
- Inspect `stagecut review-sheet screenplay.json -o review.png --json` before attaching to the PR.
- Export `.mp4` for GitHub inline playback or `.webm` when explicit VP9 evidence is requested.
