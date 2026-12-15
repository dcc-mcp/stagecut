# Editing architecture and deployment boundaries

## What belongs in the core

The screenplay is the rendering contract. StageCut resolves media and timing in the compiler, then composes frame-local effects before sending each frame to an encoder. The default installation keeps the existing Rust CLI and replaceable FFmpeg libraries. This change enables a parse feature on the existing JSON dependency. It adds no mandatory crate, Python environment, browser, driver, model or network service.

The scene timeline is half-open. A scene owns its incoming transition and reveals over the preceding scene's held tail. The renderer computes that tail once per transition. A preview session shares decoded inputs across samples. It retains at most three decoders, two stills and one outgoing canvas, in addition to graphics, backdrop and encoder state. A contact sheet consumes full-resolution frames one at a time. A 3840 × 2160 RGBA frame occupies about 31.6 MiB. Nine such frames would consume about 285 MiB before decoding and compositing costs.

A recording uses source-space coordinates. Multi-scene overlays use the output canvas. An opaque privacy region must be sealed before generating an inset or blurred background and restored after overlays. OTIO stores scene canvas effects under StageCut metadata. Local project import and export anchor existing relative paths to their originating document. Those paths can identify a workstation. Publish slot-only templates rather than local bindings. Recording-space privacy masks block conversion until the original is baked. An editor that strips custom metadata may discard those effects. Send a baked master for any public or privacy-sensitive handoff. Never use the optional original-source handoff for confidential material.

## Optional boundaries

| Requirement | Core path | Optional tool |
| --- | --- | --- |
| Review a spoken demo | Use captions and recorded speech | The standard-library rough cut helper consumes existing SRT cues. It never starts a transcription service. |
| Preview a long edit | Render a time slice and inspect frames | An external scheduler can consume the helper's frame ranges. Independent preview files each contain a cover frame. |
| Export a high-rate master | Native H.264 within Level 5.2 throughput | Explicit FFmpeg executable with NVIDIA encoding. Measure the actual device. |
| Reuse creative decisions | Local library and project templates | Direct HTTPS slot templates with caller-supplied hashes and media. |
| Hand off to a desktop editor | Built-in OTIO project | Install the external XML or EDL adapters only on the interchange workstation. |
| Publish | Generate files and validate cadence | Upload separately with an authorized platform identity. Do not place browser state or publishing credentials in templates. |

## Comparison and gaps

- [Remotion agents](https://www.remotion.dev/docs/agents/) and [HyperFrames](https://hyperframes.heygen.com/) also offer coding-agent workflows. StageCut specializes in capture evidence, shot timing and DCC annotations. An arbitrary web composition can exceed its fixed effect vocabulary.
- [Remotion Lambda](https://www.remotion.dev/docs/lambda/) distributes rendering across workers. StageCut can produce a preview plan but has no distributed queue, remote cache or frame-accurate distributed audio assembly.
- [Descript shortens word gaps](https://help.descript.com/hc/en-us/articles/10164807277453-Adjusting-word-gaps-in-bulk). StageCut can preview explicit omissions and shorten internal gaps in an existing SRT. Subtitle gaps provide no guarantee of silence. Word alignment and speaker separation remain external.
- [Screen Studio zooms](https://screen.studio/guide/adding-editing-zooms) and [cursor controls](https://screen.studio/guide/cursor) informed the recording workflow. StageCut now plans crop-aware gestures, visual estimates and idle pointer fades. It exposes editable JSON rather than a direct-manipulation timeline.

## Recording direction and verification

The [recording guide](../plugins/stagecut/skills/stagecut/references/recording-director.md) covers the CLI contract. Capture import stays offline. The importer checks decoded segment times against the frame map and reports video digests. An event log is needed to prove an operation completed. Neither a valid hash nor motion alone proves a particular action.

Pointer events, timed highlights, optional pixel-change analysis and source-time focus files feed one shot planner. External trackers can provide rectangles without fabricating cursor gestures. Renderers consume normal keyframes and masked lens patches. Each clip camera runs on a local scene clock. A comparison can play both sides at 1× with independently fitted crops. OTIO metadata retains clip framing, compare-only media paths and canvas magnifiers.

For custom graphics, [Remotion PNG sequences](https://www.remotion.dev/docs/renderer/render-frames) and [HyperFrames exports](https://hyperframes.heygen.com/tools/ai-motion-graphics) can feed the existing local image sequence or clip boundary. StageCut does not install either renderer. Use the screenplay source kind `sequence` for numbered PNGs.

The next integration priority is a local, opt-in speech adapter emitting timed cues with source ranges. Keep inference on the provider side, with explicit consent before sending media to a service. A second priority is content-addressed render jobs with deterministic asset manifests. Reuse the compiler's frame ranges and verify audio seams before enabling distributed assembly.

## Browser routing

An empty DCC instance registry is not a browser discovery failure. Run the read-only browser capability report, then bind a project-owned DCC-CUA task to the intended native window and exact tab. Distinguish advertised capability, attached profile, connected extension, session state and authorization. Never infer a usable upload control from a visible button label. A browser workflow needs a current file-input reference and post-upload verification. Honor host interruptions and workspace routing restrictions.
