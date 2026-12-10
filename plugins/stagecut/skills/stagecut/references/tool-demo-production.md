# Tool Demo Production

Use this checklist for tool introductions, feature walkthroughs, PR demos, and Skill publishing tutorials. The finished video should let viewers identify the tool, follow the operation, recognize a successful result, and recover from a likely error.

## Plan from a real task

1. Name the tool and the problem it solves in one line. Pick one outcome the audience can recognize and one or two capabilities that make it possible. Name the input and any prerequisite that affects the result.
2. Run the actual application, CLI, DCC scene, or listing workflow on a test workspace or an authorized staging target. Sample inputs are fine. Read back the generated file, changed scene, or registry state. Label a fixture, dry run, or reenactment on screen when viewers could confuse it with a production result. Use intro cards or graphics to explain the workflow and live evidence to show what happened.
3. Sketch each beat before recording. Note the visible starting state, the actual control or command, the expected result, and a short caption. Mark transitions that need uninterrupted evidence, such as submitting a package and seeing the registry confirm it.
4. Rehearse with safe inputs. Clear private paths, notifications, credentials, and unrelated windows. For a live publish or another shared-state change, verify the destination and that the user authorized that action.

| Beat | What the viewer should see |
| --- | --- |
| Orient | Tool name, purpose, and the starting screen or input. |
| Operate | The real menu, button, shortcut, or command and the resulting state change. |
| Verify | The result opened or read back in its destination, with a recognizable artifact or status. |
| Recover | A likely error, the smallest corrective step, and a successful retry or verified checkpoint. Use a sandbox to induce an error. |
| Close | A steady view of the verified result, then a fade out. |

Aim for 15–30 seconds for a short PR walkthrough. Give a teaching demo enough time to show the necessary prerequisites, verification, and recovery steps.

## Capture the action and the result

- Verify the starting state and capture the actual tool with safe data. For DCC-MCP UI work or workflows explicitly using DCC-CUA, follow the StageCut skill to bind the exact target before observing or acting. Capture that window with `stagecut record --window WINDOW_ID`.
- Start rolling 1–2 seconds before the first action. Leave the cursor still and clear of the target. After the final verified change, keep recording for at least 2 seconds so the result can be read. Leave extra time for I/O, builds, and renders.
- Log each action and readback against the recording clock. Add click markers only for verified events with known coordinates. A highlight and caption can identify an accessibility invocation or typed host operation without depicting a physical click.
- Preserve the actual diagnostic and recovery run locally. Show the part of the message that identifies the failure. Label a separately recorded recovery or accelerated wait. Before retrying a timed-out operation, read the destination to determine whether the first attempt completed.

## Edit for orientation and readability

- Open on a stable overview so viewers can locate the workspace. Push in only when detail helps explain an action. Start with a modest `1.2×–1.6×` zoom and hold while the action and response play. Keep the control label and changed state in view. Pull back when context changes or to close. Keep the frame steady between those moves.
- Leave room for a short opening hold and keep the final result visible for 1.5–3 seconds before the fade-out. Start with a 0.3–0.5 second fade in and a 0.4–0.7 second fade out. End on a few stable black or neutral frames. Keep essential actions and captions clear of both fades.
- In StageCut, use a timed full-canvas RGBA PNG sequence in `edit.graphics`. Fade from opaque to transparent at the start and reverse that at the end. At 24 fps, 12 frames cover 500 ms. Keep action captions, highlights, reconstructed cursors, and speed badges off the transition because StageCut draws annotations over graphics. Use `edit.cover.at_ms = 0` to avoid a bright prepended frame. For the thumbnail, export a separate PNG with `stagecut frame` at a clear outcome. For a fade over every composited layer or over audio, apply it in the finishing compositor and recheck the deliverable.
- Keep first-time actions and immediate responses at normal speed. Trim idle setup or accelerate repeat work with `edit.clips`. Recheck the story timeline after cuts. Recorded events use source time, camera and captions use story time, and StageCut shifts exported SRT cues past the prepended cover frame.
- Caption each key operation as a verb and the actual control or command. Add its purpose or result when helpful. “Select Validate to check the package” and “Open Version history to confirm 0.4.0 is listed” help viewers follow the action. Put one instruction on screen at a time, keep it visible through the response, and keep it clear of the evidence. Use `edit.captions` for on-screen guidance and localized graphics when the text needs a particular font. Export language-specific SRT for platforms that support it.
- Keep the demo understandable on mute. If adding music or effects, synthesize them with code, time them to verified actions or transitions, and keep speech legible. Add the generated WAV as a cue with `--narration`. The default MP4 encodes the mix as AAC. [Narration, subtitles, and graphics](narration-and-graphics.md)

## Worked example for a Skill publishing tutorial

Use one sample Skill. Keep its slug, version, and intended destination consistent across the recording. For a StageCut Skill package, `python scripts/validate_plugin.py` checks the manifests and `python scripts/package_skills.py` builds the local archives. Use the chosen registry's documented commands for its own dry run, publication, and install steps.

| Approximate beat | Capture and narrate |
| --- | --- |
| 0–5 s | Identify the Skill and what a user can do after installing it. Show its manifest, slug, and version. |
| 5–16 s | Run the validator and build the package. Show the checked manifest and the generated archive. |
| 16–29 s | Show the destination and the preview or dry-run result. For an authorized publication, capture the submit action and read back the listing to confirm its slug and version. Mark unpublished footage “Dry run”. |
| 29–43 s | Install the published version in a clean test profile and invoke a representative task. For a dry run, install the staged archive where supported and label it as a local install. Show the expected task result. |
| 43–55 s | Show one representative recovery. For example, capture a broken reference in a disposable copy, correct the path, rerun validation, and show it passing. Return to the verified result and fade out. |

If a publish request times out, query the registry for the expected slug and version before retrying. If that version is already listed, compare its metadata or digest with the staged package before deciding whether publication succeeded or a version bump is needed. Pause recording around any sign-in or authorization prompt and resume from the verified state.

## Review and publish

1. Run `stagecut validate screenplay.json --json`. Inspect `stagecut frame` output for the opening, first action, detail shot, and final result. Inspect frames inside both fades when used. Confirm that labels, results, and privacy masks are legible at playback size.
2. Watch the full render with sound and muted. Check the first and last frames for flashes and abrupt cutoffs. Check subtitle timing after trims, cropped controls, and whether the final result or error can be read. Verify the result independently in the target application or registry.
3. For sharing, start with the default **1280×720, 24 fps, H.264 `yuv420p` MP4** and AAC when audio is included. Verify the player or download in the delivery destination. Give retakes distinct output paths. [PR demo workflow](pr-demo-workflow.md)
4. Keep the source take, screenplay, and exact verified tool version with the demo. Record a repeatable fix next to the step where it belongs so the next run can use it.

| Symptom | Recovery |
| --- | --- |
| Black, frozen, or wrong window | Recheck the exact binding, capture permission, and visible starting state. Inspect a short take before repeating the full run. |
| Input is acknowledged but the scene or screen stays the same | Read the actual UI, scene, or output state. Retry only after confirming the previous action had no effect. |
| Caption or highlight drifts after a cut | Re-map the cue to edited story time and render review frames on both sides of the cut. |
| Publish or install fails | Show the safe diagnostic, repair the prerequisite or package in the test workspace, then retry and verify the destination. |
