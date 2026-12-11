# Choose the shape of the demo

Use the same StageCut recording and screenplay workflow for each format. Pick
the format by what the viewer needs to learn. [Tool demo production](tool-demo-production.md)

| Deliverable | Structure | What to verify |
| --- | --- | --- |
| PR demo | 15–30 seconds around one change. Open on the starting state, demonstrate the changed action, and hold the verified result. | The real behavior is readable at the size of the PR player. The uploaded video plays inline where supported. |
| UI walkthrough | Establish one control and its starting value, operate it, then hold the application response. A single scene may cover the whole change. | The viewer can identify the control and the resulting state. |
| Technical showcase | Follow real production work from its input through consequential edits and handoffs to the final output. Let the number of stages determine the length. A short PR cut can accompany the complete walkthrough. | Each host shows a production operation, its effect, and the actual artifact consumed by the next stage. |
| Demo reel | Start with the strongest result. Follow with a few distinct shots that each show a different capability. End on a still, readable result and use a consistent caption and transition style. | Shots are legible without pausing. A matching cut preserves an object, panel, or motion between shots. |
| How-to or Skill publishing | Show prerequisites, the actual operation, destination readback, and a representative recovery. Let the workflow determine the duration. | A viewer can repeat the workflow and tell whether the retry succeeded. |

For a reel that uses multiple sources, edit each real take as its own screenplay.
When combining them into a single delivery, use an optional finishing compositor
for the assembly. Use consistent dimensions and frame rates, then verify the
finished export.

## Technical showcase staging

Choose the shot by the question it answers. For each production stage, write
down the incoming asset, the operation the artist performs, the control or
viewport involved, the visible result and the native readback. Match the
export to the next host's import using an asset identifier or file digest.

In a Houdini walkthrough, frame the Network Editor before dispatching the MCP
call that creates nodes. Hold until the new nodes appear. Leave the connection
being demonstrated open, film CUA dragging the real output socket to the input
socket, and verify both endpoints and the resulting geometry in Houdini.
Keep the same Buddy visible when MCP starts the cache export. Show waiting
while the host is busy and completion once the archive has been written and
reopened. For asynchronous jobs, record the native job result separately
from its submission acknowledgement. Keep a failed export visible as a failure.

| Stage | Real mouse work to film | Detail to hold and verify |
| --- | --- | --- |
| Modeling | Select working geometry and drag a bevel or hinge control. | Edge profile, clearance and dimensions on the actual mesh. |
| Look development and camera | Drag a material parameter or move a camera key. | Grain and reflection at the new value, or framing at the edited key. |
| Dynamics | Wire a solver input, edit a release parameter or operate the playhead at the release. | Connected node or changed value, followed by the first moving pieces and their settled state. |
| Engine assembly and lighting | Adjust a light or exposure control and key the change in the sequence. | Imported scale, cache alignment, keyed values and contrasting rendered poses. |

Use scoped DCC-CUA observations and pointer actions when filming mouse work.
Start the recorder before the gesture. Capture the real pointer, its source
coordinates and action timing. Confirm the changed scene state in the host.
Identify scripted production steps and semantic invocations by their actual
route. Build pointer badges and trails only from measured pointer events.

Open wide enough to identify the host, asset and working agent. Push in
before the edit so the control name, starting value and pointer are legible
at the delivery size. Hold the camera through a drag or node connection,
keeping its endpoints in frame. After the response, cut to the affected
surface, fracture edge or camera composition, then pull back for the handoff.
Recheck source bounds and DPI after moving or docking a window.

Review difficult lighting on the source render at the opening, transition
and final pose. Inspect representative wood grain, metal highlights, flame
cores and fracture interiors separately. Compare exposure changes at matching
camera poses. Retune the scene lighting, exposure or bloom when important
surface detail is lost, and render the corrected sequence before editing.

For multi-agent work, record the initial coordinator, the assigned agents
working in the relevant windows and the return to rest. Inspect the actual
bodies and role labels at player size while tasks overlap and between calls.
Frame an exterior companion together with its host, verify the sampled pixels
and redact unrelated regions before sharing.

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
