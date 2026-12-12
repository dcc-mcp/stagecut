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

## Frame the subject and the tool

Choose the frame for the delivery aspect ratio. Check the actual camera gate
or recorded window at the size viewers will see. Keep a little space around
the silhouette and extra room in the direction of movement.
For a single prop, try filling roughly three quarters of the limiting frame
dimension, then preview its full motion. For a control close-up, leave at
least enough surrounding space to see how the pointer gets there and where
the changed value or connected node appears.

| Subject | Establishing frame | Detail frame |
| --- | --- | --- |
| Authored 3D shot | Start with the camera assigned to this shot or camera cut. With several cameras, inspect their views at the relevant frames. Check that the subject stays readable at the beginning, middle and end. | Use an authored detail camera when it shows the feature. Preserve the shot's screen direction on the return. |
| Single object without a usable shot camera | Frame the selected object's bounds in the viewport. Center its projected silhouette and choose a front three-quarter view or the angle that best explains its shape. Leave room for doors, moving parts and cast shadows. | Retain enough of the surrounding form to locate a joint, finish or fracture edge. Use a presentation view or a camera copy for adjustments that would change the artist's shot. |
| Standalone or hosted tool | Show the full working panel, its input and its output. For a docked or floating tool, include the host viewport and the object it changes. Arrange panels on the real desktop before recording. | Keep the control label, value and resulting change together where possible. In a node editor, keep the affected object visible beside the graph. If a socket needs the full frame, establish both views first and return to the resulting object after the connection. |

Start a push-in from a steady wide shot. Center the crop on the feature with
room for its label, the pointer approach, the complete drag path and the
response. Pan and zoom together over several frames, settle before input,
hold through the operation, then ease back after the viewer can read the
result. Match scale and position when cutting between shots. The smallest
zoom that makes the detail readable usually leaves the best context.

For `edit.camera`, place a wide key at zero to open on the steady shot, then
another wide key at the start of the move to preserve the opening hold. Add a
detail key before the gesture, a matching detail key after the response, then
a wide key at the end of the return. The first camera key must be at zero:
starting it at the end of the hold is rejected. Use story time after
trimming waits. Inspect the first, middle and last frames of each move at
normal playback speed. Adjust the timing or padding if a label touches the
edge, an endpoint leaves the crop or the camera jumps on a cut.
[Screenplay camera keys](screenplay-contract.md)

## Technical showcase staging

Choose the shot by the question it answers. For each production stage, write
down the incoming asset, the operation the artist performs, the control or
viewport involved, the visible result and the native readback. Match the
export to the next host's import using an asset identifier or file digest.

In a Houdini walkthrough, frame the Network Editor before dispatching the MCP
call that creates nodes. Hold until the new nodes appear. Leave the connection
being demonstrated open, film CUA dragging the real output socket to the input
socket, and verify both endpoints and the resulting geometry in Houdini.
Only for an explicit MCP dispatch with companion feedback, keep the same
DCC Buddy visible through the cache export. Show waiting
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

Establish the host, asset and working agent in the same shot. If the worker
excludes its overlay from capture, the agent cannot appear in that shot:
record the host alone and show the agent in a separately labeled replay with
its source and timing. Keep the same-shot framing whenever the overlay is
capturable. Recheck source bounds and DPI after moving or docking a window.
Carry the previous stage's result into the next host's opening frame so the
handoff is recognizable.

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
