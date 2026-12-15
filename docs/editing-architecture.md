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
- [Descript](https://www.descript.com/features) offers transcript editing and Studio Sound. The SRT adapter requires timed input and human-selected omissions. Word-level alignment, speech enhancement and speaker separation would require a separate provider.
- [Screen Studio](https://screen.studio/) combines recording, automatic framing and sound polish. StageCut has scripted camera controls and a review workflow. It has no comparable direct-manipulation timeline interface.

The next integration priority is a local, opt-in speech adapter emitting timed cues with source ranges. Keep inference on the provider side, with explicit consent before sending media to a service. A second priority is content-addressed render jobs with deterministic asset manifests. Reuse the compiler's frame ranges and verify audio seams before enabling distributed assembly.

## Browser routing

An empty DCC instance registry is not a browser discovery failure. Run the read-only browser capability report, then bind a project-owned DCC-CUA task to the intended native window and exact tab. Distinguish advertised capability, attached profile, connected extension, session state and authorization. Never infer a usable upload control from a visible button label. A browser workflow needs a current file-input reference and post-upload verification. Honor host interruptions and workspace routing restrictions.
