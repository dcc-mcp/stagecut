# Direct a recording and verify movement

Use the CLI and skill from the same build. Check `stagecut auto-camera --help` and
`stagecut import-cua --help` before using an older installation. This workflow edits
local files. Keep all application observation, input and recording within the
authorized host route. No additional model, service or browser is required.

Read `doctor --json` before recording. Use `runtime.current_version` to identify
the actual build. At handoff include `capture.runtime.update_status` and the latest
version when known. If the fields are absent, use `--version` and `--help`.
Do not interrupt a take to install an update.

## Choose the source

| Available evidence | Action |
| --- | --- |
| StageCut recording or encoded capture | Pass the adjacent JSON report to `auto-camera`. This keeps source pixels, event times, capture FPS and the first audio stream, if any. |
| DCC-CUA recording | Verify the finalized manifest beside the original MP4s and JSONL. Keep its directory together. Use the imported screenplay. |
| Old recording without clicks | Prefer authored highlights or a focus track. Use `--visual` to estimate areas of change and review every suggestion. |
| Existing recording screenplay | Keep the authored clips and camera. Add `--replace-camera` only to replace explicit keyframes. |

For a single segment use the recording workflow below. A multi-segment
manifest produces a scene timeline. For that case, validate and render
`take/base.json` directly, or direct each MP4 separately and copy its keys
to the matching clip as described below.

~~~sh
stagecut import-cua take/showcase.manifest.json -o take/base.json --json
stagecut auto-camera take/base.json --visual --dry-run --json
stagecut auto-camera take/base.json --visual --zoom 1.55 -o take/cut.json --json
stagecut validate take/cut.json --json
stagecut lint take/cut.json --json
stagecut review-sheet take/cut.json -o take/check.png --blind --json
stagecut render take/cut.json -o take/cut.mp4 --json
stagecut audit take/cut.mp4 --json
~~~

Omit `-o` on `import-cua` to verify only. The importer checks contiguous segment
indices, durations, decoded sample counts, presentation times, frame-map SHA-256
and pause boundaries. It returns SHA-256 for each video. The map attests timing,
not media identity or task success. Check the media hashes against your capture
receipt and review the operation readbacks separately. Older manifests without a
map produce a warning and `mapping_verified: false`. Partial files are rejected.
One segment becomes a recording. Multiple segments become ordered scenes.
The producer's nominal FPS is an output setting. Inspect actual timestamps for
uneven sampling. A different destination directory may require local absolute
asset paths. Share a relative project or a slot-only template.

New edits from a video, a capture report or a CUA manifest use the encoded window
size, rounding odd dimensions up to even pixels. An existing screenplay keeps
its render settings.

## Native Windows input

When the recording Host supports `dcc-cua-native-input-v1`, set
`DCC_CUA_RECORD_INPUT_TIMELINE=1` in that Host before starting the bounded
recording task. Use the same exact target and session for recording and actions.
Keep the recording's input JSONL beside the MP4 and capture map. Check both
`mapping_verified` and `input_verified` after import. An older runtime may omit
native input. Never fill in missing gestures from an assumed action plan.

The input clock covers successful DCC-CUA exact-window injections. It does
not monitor other applications or physical keyboard activity. The pointer
track retains click positions, measured double-click gaps and sampled drags.
Modifier shortcuts can use the existing keycap style. Add `--mouse-badges`
when an instructional cut needs gesture labels. Positive wheel deltas mean
right or down. Negative deltas mean left or up. The director groups nearby
same-direction wheel steps in a clip and compares scene scaling with translation.
Read `wheel[].effect` for the estimated response. Leave `unknown` unresolved.
The camera holds an overview during a wheel action whether or not its effect
is identifiable. Explicit focus tracks and manual cameras still take priority.

## Select focus

~~~sh
stagecut auto-camera raw.json --response-ms 520 --dwell-ms 1200 --zoom 1.6 --cursor-idle-ms 850 -o guided.json --json
stagecut auto-camera raw.mp4 --focus-track track.json --magnifier --zoom 2.2 -o detail.json --json
~~~

The optional external track is data only. A local tracker or an authorized DCC-CUA
readback can supply a rectangle. Give window-relative physical pixels, never
desktop coordinates. Omit `dimensions` when coordinates already use encoded
pixels. Use **source** milliseconds from the captured media clock, including any
pause mapping. A focus entry creates no pointer or click evidence.

~~~json
{
  "version": 1,
  "dimensions": {"width": 3840, "height": 2088},
  "targets": [
    {"start_ms": 2048, "end_ms": 2898,
     "rect": {"x": 1572, "y": 162, "width": 88, "height": 45}}
  ]
}
~~~

For safe multi-aspect reframing (`--aspect 16:9`, `1:1`, `9:16`, or any `W:H`),
an optional `version: 2` track may add `control_areas`, per-target `role`
(`subject` or `control`), `confidence` (`0.0–1.0`), `valid` (motion validity
mask), and `reset` (shot-cut/seek discontinuity). Version 1 tracks remain
supported unchanged.

~~~sh
stagecut auto-camera raw.json --focus-track track_v2.json --aspect 9:16 --safe-margin 0.08 --min-confidence 0.35 -o portrait.json --json
~~~

When `--aspect` is set, the JSON report includes `reframe` metrics comparing
baseline and reframed plans (`subject_coverage_ratio`,
`control_coverage_ratio`, `out_of_frame_events`, `edge_margin_violations`,
`dropped_events`, `cut_resets`, `full_view_fallbacks`,
`max_pan_speed_norm_per_s`, and `avg_motion_lag_ms`). Output dimensions are
written with `render.fit: true` whenever the target ratio differs from the
source, preserving captions and opaque privacy masks without cropping content.

Start with camera only. The CLI defaults to `--focus-mode hybrid`. It compares
a pre-click sample with one up to 450 ms later, bounded by the next action
and the current cut. `result_ms` is the sampled time in the edited story.
`--focus-mode pointer` skips this pass. Inspect the trigger and the result
together, especially on slow pages. Use an external track for known bounds.

| What the viewer needs | Direction |
| --- | --- |
| Action is already legible | Hold. Keep effects off. |
| A tab or sidebar changes another pane | Keep both visible. Check `split_view` or `overview` framing. |
| A tree, table or graph repaints across separated rows | Treat the whole `panel` as the result. Keep its labels and navigation visible. |
| Several tabs share one preview | Hold the wider view if the next panel fits. Check for a small sideways jump or a zoom pulse between tabs. |
| The application opens a drawer and dims its own background | Keep an overview. Leave the application's own emphasis intact. |
| A single value is unreadable | Try a tighter frame or a lens. Avoid layering effects. |
| A legible, isolated change is still hard to locate | Preview `--spotlight --dry-run --json`. Inspect the proposed time and clear area. |

The optional selector only considers `local_result` and verified track regions
with at least 900 ms to read. It keeps a clear interval of six seconds between
lights, dims by 20% for at most 1.4 s and applies no blur. `--max-spotlights N`
limits the total including retained cues (default one per started 15 s, up to
four). No minimum applies. Do not add manual lights to compensate for rejected
shots. Check the `spotlight` reason and selected `spotlight_window_ms` on each
shot. Inspect the encoded frames during that interval and the adjacent pan.
For a multi-pane recording, also inspect the first settled frame after each
action. An evenly spaced contact sheet can miss a short-lived result.
Keep native recording timestamps separate from browser action receipts.
If the recording has no pointer track, use verified coordinates only, document
any timing estimate and keep the original import unchanged.
Keep manual work unless deliberately replacing it. To clear all lights use
`--spotlight --replace-spotlights --max-spotlights 0` with a new output path.

An explicit track wins. Otherwise visible clicks, double clicks and drags take
priority over timed highlights. Move and scroll events alone never request zoom.
With no usable target, `--visual` samples selected clips at 250 ms intervals.
It ignores masked cells and filters tiny or widespread changes. Motion, captions
and popups can still be mistaken for the intended control. The report includes
`focus_source`, proposed `shots`, the materialized keyframe count and warnings.
Review the target and crop before delivery. If StageCut finds no usable target,
it leaves the camera unchanged and reports a warning.

For repeated renders use `"camera_auto": {"zoom": 1.6}` under `edit` or bake
the CLI result once. A left drag frames its sampled path. A middle or right drag keeps the viewport
steady for navigation. Use `--mouse-badges` only when the viewer needs the
specific button and chord. See the [gesture contract](screenplay-contract.md#mouse-gestures). Rapid
actions share a wider frame. Nearby shots pan directly and long gaps allow a
return. `edit.style.camera_response_ms` controls the approach. Reduced motion
holds a full frame. `edit.style.cursor_idle_ms` accepts 200–60000 ms and affects
the drawn cursor only. Omission preserves legacy visibility.

Use `--trim-idle` on silent, low-change walkthroughs after reviewing the source.
The detector accelerates eligible gaps of at least 2.5 s to 5×. It preserves
existing cuts, non-unit speeds, protected editorial spans and external focus
intervals. It retimes masks outwards. Continuous `edit.audio` is incompatible.
Do not use automatic idle acceleration on wind tests, simulations or playback
where timing is evidence. Use the transcript helper for spoken footage.

## Keep the viewport visible

Use `--magnifier` to keep the existing camera and add a lens instead of a full
push-in. In a recording, omit `center` to follow pointer positions. In a scene
use a fixed canvas center. Radius is in 720p reference pixels, zoom is 1.05–6.
Later overlapping lenses win. The lens samples masked pixels before graphics,
captions and the pointer. Opaque masks remain in force. A readout card shows
one to six literal field/value pairs from a verified host readback. It does
not query the host or invent intermediate values.

~~~json
{
  "magnifiers": [{"start_ms": 900, "end_ms": 2300, "center": {"x": 560, "y": 130}, "zoom": 2.1, "radius": 90}],
  "cards": [{"start_ms": 850, "end_ms": 3100, "card": {
    "kind": "readout", "title": "Wind settings", "position": "top_left",
    "rows": [{"label": "SharedBend", "value": "2.0"}, {"label": "SharedSpeed", "value": "0.18"}]
  }}]
}
~~~

A `clip` scene can use its own `crop` and flat `camera` array. Copy an exported
track only when its duration and source interval match that clip. Centers stay
in full source pixels. Keyframes use **local scene time** starting at zero,
after speed changes. Do not combine camera and Ken Burns or add tilt to these
keys. Global recording camera settings do not apply to a multi-scene timeline.
Use a baked master for recording-space masks when handing off via OTIO.

## Compare real movement

Each source side in a `compare` scene can opt into `"play": true`, a source
`crop` and `fit_mode`. At each scene time both sides sample their own `at_ms`
plus elapsed time at normal speed. Both inputs must cover the entire duration.
Omit `play` for a still. Audio is not mixed from comparison panes. Use matching
camera, geometry, viewport, color and offsets. Label separate takes as such.

StageCut adds one cover frame before the story. When pairing an unedited input
with a StageCut render, advance the rendered side by one frame. For example,
at 24 fps use `at_ms: 0` for the original and `at_ms: 42` for the render.
If both inputs have the same cover duration, keep their offsets equal.

~~~sh
stagecut audit capture.mp4 --region crown=473,110,243,240 --region root=579,468,22,24 --region sky=420,117,65,105 --threshold 18 --start-ms 600 --end-ms 6600 --json
~~~

Regions are encoded pixels. The time window is half-open and affects only
regional metrics. The full-video cadence and audio checks still run. Each pair
counts a pixel if any RGB channel changes by at least the threshold. The report
includes pair count, mean, median and 95th percentile percentages. Match sample
spacing across takes before comparing. These percentages measure changed area,
not wind speed, displacement or physical angles. For actual displacement use a
fixed-camera landmark and report units, sampling interval and uncertainty.
