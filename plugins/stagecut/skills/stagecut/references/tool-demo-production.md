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
- Log each action and readback against the recording clock. Add click/drag events **only** for authentic, verified interactions where the target control or 3D manipulator is visibly painted in the footage — **never fabricate synthetic `recording.events` over blank, unrepainted, or guessed panel regions**. StageCut renders expanding click ripples (double rings for double-clicks, button-tinted) and drag origin-to-cursor trails automatically from recorded `click`, `double_click`, and `drag` events unless `style.reduced_motion` is true.
- **Let the host UI repaint before clicking or capturing**: Never bundle scene open, selection, layer creation, and screenshots inside a single synchronous DCC Python call — docked Outliners, Channel Boxes, and Layer Editors remain blank until the host event loop idles. Yield between steps and confirm the panel is visibly populated before interacting.
- **Use real DCC-CUA mouse clicks & drags for live manipulation**: For rig pull/stretch tests (dragging a NURBS control or Move/Scale gizmo up and down), Channel Box virtual-slider drags, or Display Layer `V` toggles, drive the live window with scoped DCC-CUA (`dccmcp ui-control act` for DCC-MCP projects) so the cursor, manipulator highlight, UI control state, and 3D deformation respond together in real time. Hold briefly on press and release so every click ripple and drag path is unmistakable.
- **Audit every click and drag frame before rendering**: Run `stagecut frame /abs/path/screenplay.json --at-ms <story_ms> -o /abs/path/audit.png` and visually verify the cursor + ripple/trail lands on a real, populated control or active 3D gizmo (never an empty panel). `--at-ms` takes **story time**, not raw `source_ms`; recorded events use source time, so first convert each event with `story_start + (source_time - source_start) / speed` for a source time inside a clip. For a click, audit a frame just after the click's story-time instant. For a drag, audit a frame **inside** the drag interval, not at its mapped endpoint — the trail is excluded at the endpoint. For headless or typed MCP steps that genuinely have no physical mouse click, use a timed labeled highlight (`edit.highlights` with `label`) or dispatch-only DCC Buddy cue instead of faking a pointer click.
- Preserve the actual diagnostic and recovery run locally. Show the part of the message that identifies the failure. Label a separately recorded recovery or accelerated wait. Before retrying a timed-out operation, read the destination to determine whether the first attempt completed.

## Plugin and composite tool demo standard

When demonstrating a DCC plugin, Studio tool, or multi-step composite workflow, treat the demo as a **verifiable proof of functionality**, not a montage of quick flashes:

1. **Frame the tool and the subject together**: Arrange panels before recording so the viewer sees the hero 3D object / main workspace *and* the active tool panel (e.g., viewport + Outliner/Channel Box or plugin UI) in clear spatial relation. For a rig or asset showcase, follow the subject's motion cleanly; for a tool-heavy step, keep the control label, the click/toggle, and the resulting scene change legible in the same frame (or establish both wide, push in for the edit, and pull back for the result).
2. **Demonstrate plugin loading and activation**: Show the plugin actually being loaded or enabled (Plug-in Manager, Add-ons preferences, or verified startup load command) and confirm its active registration (menu, shelf, node type, or status readback) before using it.
3. **Follow the official documented workflow**: Drive the plugin according to its official documentation (real menus, commands, flags, and parameter toggles). Make every meaningful mouse click, attribute edit, and switch toggle unmistakably visible via recorded pointer ripples, labeled `edit.highlights`, or dispatch-only DCC Buddy cues.
4. **Prove the plugin works (verification gate)**: After running the tool, show independent evidence that it succeeded — before/after viewport response, inspected scene/node state, exported file, or passing test/validation output. A button click without a visible, verified outcome is not a passing demo.

| Quality Gate | Pass Standard | Fail Example |
| --- | --- | --- |
| Composition | Hero object and active tool panel are both legible; camera follows the subject or returns wide after detail zooms. | Panel covers the subject, or tiny UI is unreadable at 720p. |
| Click & edit clarity | Every key click, toggle, or attribute change shows a visible click ripple, drag trail, labeled highlight, or Buddy cue with enough hold to read. | Parameter changes in 1–2 frames with no pointer or highlight cue. |
| Plugin load evidence | Viewer sees the plugin loaded/enabled and its UI/command registered. | Plugin is silently pre-loaded with no indication how to enable it. |
| Doc-aligned usage | Steps match the official plugin docs and real parameters. | Unexplained ad-hoc script hides what the plugin actually does. |
| Verified outcome | Result is read back or visually proven (before/after, stress pose, or output check). | Recording ends right after clicking Apply with no verification. |

## Edit for orientation and readability

- Open on a stable overview so viewers can locate the workspace. Push in with silky `camera` keyframes (`[hold_end, arrive, hold_leave, return]` at `1.2×–1.65×` zoom) when detail helps explain an action, and ALWAYS pair bottom/edge spotlights with camera pan+zoom so the spotlighted panel sits centered and legible rather than stranded at the bottom edge. Reserve spotlights for 2–4 key hero beats per 30–60s video (`dim: 0.24–0.34`, `blur: 4–6`, `feather: 44–56`).
- Keep `edit.style.caption_position: "auto"` and `edit.style.caption_theme: "auto"` so captions never collide with bottom spotlights (lifting to Top automatically) and stay crisp against both dark and light UI surfaces; keep captions concise (single-line at default `caption_scale: 1.0`).
- Use `"style": "blur"` (`strength: 12–18`) in `edit.redactions` for cosmetic privacy (emails, usernames, non-secret local paths) so blurred UI looks intentional like subtle spotlight bokeh rather than a broken black/white box; keep opaque `frosted` / `solid_black` for secrets and API keys. When blurring an application sidebar (recent tasks, chat groups, bottom-left account avatar/username), cover the full vertical extent down to the window bottom and confirm zero leakage in review frames. When delegating screenplay authoring to another agent, pass the verified `recording.events` JSON path, explicit sidebar/profile redaction rectangles, and any bilingual caption requirement (`"中文\nEnglish"`) upfront so the first render passes QA.
- When capturing horizontal/vertical drags (splitters, sliders, node canvases), sample dense `pointermove` events (~25–35 ms spacing) so cursor movement tracks the dragged divider continuously at 1:1 cadence without stop-start springs.
- Leave room for a short opening hold and keep the final result visible for 1.5–3 seconds before the fade-out. Start with a 0.3–0.5 second fade in and a 0.4–0.7 second fade out. End on a few stable black or neutral frames. Keep essential actions and captions clear of both fades.
- In StageCut, use a timed full-canvas RGBA PNG sequence in `edit.graphics`. Fade from opaque to transparent at the start and reverse that at the end. At 30 fps, 15 frames cover 500 ms. Keep action captions, highlights, reconstructed cursors, and speed badges off the transition because StageCut draws annotations over graphics. Use `edit.cover.at_ms = 0` to avoid a bright prepended frame. For the thumbnail, export a separate PNG with `stagecut frame` at a clear outcome. For a fade over every composited layer or over audio, apply it in the finishing compositor and recheck the deliverable.
- Keep first-time actions and immediate responses at normal speed. Trim idle setup or accelerate repeat work with `edit.clips`. Recheck the story timeline after cuts. Recorded events use source time, camera and captions use story time, and StageCut shifts exported SRT cues past the prepended cover frame.
- Caption each key operation as a verb and the actual control or command. Add its purpose or result when helpful. “Select Validate to check the package” and “Open Version history to confirm 0.4.0 is listed” help viewers follow the action. Put one instruction on screen at a time, keep it visible through the response, and keep it clear of the evidence. Keep burned-in segmented chapter progress bars (`edit.chapters`) **opt-in**—omit them by default unless the user explicitly asks for a chaptered progress bar; when requested, StageCut places the subtle borderless per-segment chapter bar along the **top edge by default** (`edit.style.chapter_bar_position: "top"`) so native video player bottom seek bars never occlude it (with `"bottom"` available for borderless kiosk embeds). Use `edit.captions` for on-screen guidance and localized graphics when the text needs a particular font. Export language-specific SRT for platforms that support it.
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
3. For sharing, start with the default **1280×720, 30 fps, H.264 `yuv420p` MP4** and AAC when audio is included. Verify the player or download in the delivery destination. Give retakes distinct output paths. [PR demo workflow](pr-demo-workflow.md)
4. Keep the source take, screenplay, and exact verified tool version with the demo. Record a repeatable fix next to the step where it belongs so the next run can use it.

| Symptom | Recovery |
| --- | --- |
| Black, frozen, or wrong window | Recheck the exact binding, capture permission, and visible starting state. Inspect a short take before repeating the full run. |
| Input is acknowledged but the scene or screen stays the same | Read the actual UI, scene, or output state. Retry only after confirming the previous action had no effect. |
| Caption or highlight drifts after a cut | Re-map the cue to edited story time and render review frames on both sides of the cut. |
| Publish or install fails | Show the safe diagnostic, repair the prerequisite or package in the test workspace, then retry and verify the destination. |
