# Choose the shape of the demo

Use the same StageCut recording and screenplay workflow for each format. Pick
the format by what the viewer needs to learn. [Tool demo production](tool-demo-production.md)

| Deliverable | Structure | What to verify |
| --- | --- | --- |
| PR demo | 15–30 seconds around one change. Open on the starting state, demonstrate the changed action, and hold the verified result. | The real behavior is readable at the size of the PR player. The uploaded video plays inline where supported. |
| Showcase | Aim for 30–60 seconds around a realistic task. Establish the input, show two or three distinct capabilities, and hold on the finished scene or exported result. | Each claim has visible evidence. The final result is recognizable on a small screen. |
| Demo reel | Start with the strongest result. Follow with a few distinct shots that each show a different capability. End on a still, readable result and use a consistent caption and transition style. | Shots are legible without pausing. A matching cut preserves an object, panel, or motion between shots. |
| How-to or Skill publishing | Show prerequisites, the actual operation, destination readback, and a representative recovery. Let the workflow determine the duration. | A viewer can repeat the workflow and tell whether the retry succeeded. |

For a reel that uses multiple sources, edit each real take as its own screenplay.
When combining them into a single delivery, use an optional finishing compositor
for the assembly. Use consistent dimensions and frame rates, then verify the
finished export.

## Practices worth borrowing

- Screen Studio makes click-based zooms editable. Start from verified events
  when choosing a focus point. Keep or adjust a zoom only when it makes the
  action and resulting state easier to read. Use authored focus for keyboard
  shortcuts, semantic invocations, and DCC operations. [Screen Studio zooms](https://screen.studio/guide/adding-editing-zooms)
- asciinema can limit idle time independently of playback speed and marks
  important moments in a recording. Mark action and result boundaries, then
  use `edit.clips` to shorten waits while keeping the visible operation at
  normal speed. [asciinema player options](https://docs.asciinema.org/manual/player/options/)
- Remotion uses frame-based sequences and HyperFrames exposes inspection and
  preview in its CLI. Treat titles, callouts and lower thirds as reusable timed
  assets. Render review frames for opening, action, and outcome before encoding
  the full export. Use transparent PNGs when an optional compositor supplies
  motion graphics. [Remotion Sequence](https://www.remotion.dev/docs/sequence) ·
  [HyperFrames CLI](https://github.com/heygen-com/hyperframes/blob/main/docs/packages/cli.mdx)
