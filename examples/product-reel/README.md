# StageCut product reel

The opening plates use the five recordings under assets/showcase. The timeline illustration is built from the same cut durations, graphic intervals and LUT cues as the rendered film, with a waveform from the arrangement. It depicts an edit decision list. StageCut is a CLI. The typography is an example prompt and the installation cards are command references. No live agent session or remote hosting is implied.

## Quick start

Use a build of this checkout and the replaceable FFmpeg runtime described in the root README. A previously installed binary may not yet expose template, delivery or edit.luts. Test with stagecut template --help. To try the small template from the repository root without the Python toolchain, use fresh output filenames.

~~~sh
stagecut template templates/launch-cut.json --json
stagecut template templates/launch-cut.json --input hero=assets/showcase/voxy-rig-capability-demo.mp4 --input detail=assets/showcase/voxy-blender-capability-demo.mp4 -o trial.json
stagecut validate trial.json --json
stagecut frame trial.json --at-ms 3400 -o trial.png
stagecut render trial.json -o trial.mp4
~~~

Swap in a hero shot of at least 5 seconds and a detail of at least 3 seconds. Reposition the spotlight and check the labels on your own footage. The short template mutes source audio, adds two transition sounds, and runs for eight seconds plus the thumbnail frame.

## Reproduce the full project

Run from the repository root with uv, a compatible StageCut binary on PATH and its shared libraries. The example artwork generator uses Windows fonts (Arial, Microsoft YaHei Bold and Cascadia Mono), a standalone OpenGL 3.3 context, and the FFmpeg CLI. New plates use NVIDIA H.264 encoding. Supply --plates with a folder containing layers.mp4 (at least 3 s), wall.mp4 (at least 2 s) and formats.mp4 (at least 4 s) to reuse those inputs without a GPU. The built-in StageCut renderer works without the external NVIDIA encoder. Choose an empty output directory.

~~~sh
uv run examples/product-reel/reproduce.py build/new-reel --nvenc
uv run examples/product-reel/reproduce.py build/custom-reel --outdoor my-landscape.mp4 --nvenc --render both
stagecut review-sheet build/new-reel/preview-en.json -o review.png
stagecut render build/new-reel/film-en.json --narration build/new-reel/titles.json -o launch.mp4
stagecut render build/new-reel/zh-1440.json -o rednote.mp4
~~~

The optional outdoor source is a 16:9 SDR video of at least 6.25 seconds. The default reuses repository Maya footage so the project runs without private media. Replace the outdoor slot and recheck the composition for a subject outside the central crop. The output folder holds absolute paths for custom footage. Share slot-only templates or sanitize the bindings before distribution.

| File | Purpose |
| --- | --- |
| plates.py | Texture recorded frames onto perspective planes and render the stack, wall and three aspect ratios. |
| inset.json | Single recording camera move with a live source-space inset. |
| build.py | Build two 28-shot, 60-second screenplays, preview scripts, typography, captions and cue timing. |
| editorial.py | Compose the timeline visualization, installation instructions and template inspection report. |
| look.py | Generate a 17³ creative SDR LUT with red changing fastest. |
| portrait.py | Rebuild the 24-second mobile cut in 9:16 English and Chinese, plus Chinese 3:4. |
| score.py | Render a local stereo arrangement of the opening of J. S. Bach’s C major Prelude, BWV 846. |
| reproduce.py | Orchestrate assets, convert file references to slots, bind the templates and check equality against each screenplay. |

Music source is the [1866 Bach-Gesellschaft edition, volume XIV, edited by Franz Kroll](https://imslp.org/wiki/Well-Tempered_Clavier%2C_Book_1%2C_BWV_846-869_%28Bach%2C_Johann_Sebastian%29). The adaptation repeats opening material, orchestrates it with synthesized strings and percussion and closes on the tonic. No commercial recording is used. Source audio is muted. Both language versions use localized typography and optional SRT captions, without speech.

## Reuse a full template

The repository templates match the five generated cuts. Each *.template.json contains data only. Each *.bindings.json maps names to local assets. Supply one --input NAME=FILE per slot. File paths resolve relative to the output JSON, including paths in a template obtained over HTTPS. Use the accompanying Python helper to rebind a local project after changing its inputs.

~~~sh
python examples/product-reel/rebind.py build/new-reel/film-en.template.json build/new-reel/film-en.bindings.json -o build/new-reel/remix.json
stagecut lint build/new-reel/remix.json --json
stagecut render build/new-reel/remix.json --narration build/new-reel/titles.json -o remix.mp4
~~~

To publish a reusable remote template, host only the slot-only JSON at a direct HTTPS URL and provide the SHA-256 separately. Use stagecut template "$URL" --json to inspect it, compare with the trusted digest, then supply --sha256, --input and -o. No remote media, scripts, archives or redirects are loaded. Use a trusted host. Inspection verifies structure only. Validate the resulting screenplay before rendering. The 2 MiB limit applies to the template itself.

## Editor handoff

Install ffprobe on PATH before running the adapter commands.

~~~sh
uv run scripts/editor_handoff.py build/new-reel/film-en.json launch.mp4 -o launch.otio
uv run scripts/editor_handoff.py build/new-reel/film-en.json launch.mp4 -o launch.xml
uv run scripts/editor_handoff.py build/new-reel/film-en.json launch.mp4 -o launch.fcpxml
~~~

Use the StageCut MP4 master with its leading cover frame. The timeline excludes that cover. Each shot references the corresponding section of the rendered movie, with a continuous mix. OTIO carries StageCut metadata. Legacy Final Cut XML and FCPXML provide interchange options for desktop editors. For frame-aligned, normal-speed sources with matching cadence and known frame count, --sources substitutes original media, losing baked reframing and annotations on those shots. Retimed and generated shots stay baked. CMX EDL export is video-only and limited to 30 fps or lower. Check results in the target editor before relying on a conform. The script checks cut positions, duration and source starts with the adapter. It does not operate an editor or translate native effect parameters.

See the [delivery guide](../../plugins/stagecut/skills/stagecut/references/delivery.md) for the live encoder and file profiles, optional audio mastering and platform-specific checks.

## Portable package

After generating the five cuts, package an unmodified example project with the following command. The packer replaces the outdoor slot with repository footage, rewrites bindings to local media, includes checksums and verifies the ZIP. Inspect your assets before sharing a customized project.

~~~sh
python examples/product-reel/package.py build/new-reel build/StageCut-Template
~~~

The privacy demonstration uses the engine’s default frosted mask. Its gray core replaces the sensitive pixels before the surrounding area is defocused. Compare frames before and after the mask starts to see the effect. The example command is public. In real projects cover every frame where a secret appears.
