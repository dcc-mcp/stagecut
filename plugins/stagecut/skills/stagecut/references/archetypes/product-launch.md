# Product Launch Archetype (15–45 s)

See [delivery and templates](../delivery.md) before choosing output settings. For a feature reel, begin with a short visual result and show what changes. Use the same source interval for the baseline and the annotated version. Give each cue a reason to exist. Avoid generic slogans, overlaid control names that do not match the software, and unsupported claims of automation.

For a 60-second developer launch, reserve roughly 8 seconds for the footage and prompt, 20 for timeline, controls and privacy, 10 for grading, 9 for transitions and formats, and 13 for template reuse and installation. Match cuts on motion or strong musical accents. Hold commands long enough to read or supply them as copyable text beside the film. Treat the following shorter structure as an alternative.


Use when the user wants a high-polish product reveal, release trailer, or social announcement video.

## Pre-Production (Director Loop)
- **Reference Study (optional)**: if the user shared an inspiring launch film, run `stagecut analyze-ref ref.mp4 --out-template ref_tpl.json --json` first to extract hook length, cut cadence, palette, and beat sync.
- **Concept Pitch & Styleframe Lock**: propose 3–4 short distinct narrative pitches so the director can pick or merge beats, then lock 2–3 hero Styleframes (`stagecut frame`, or ImageGen -> Blender/Maya via `tpl_styleframe_dcc_reveal`) before committing to full rendering.
- **Reusable Templates**: start fast from `stagecut template instantiate tpl_product_launch_3beat -o launch.otiod --var hook_media=... --var hero_demo=... --var result_clip=...` (or `stagecut library list --json`).

## Narrative Spine (Value-First)
1. **0–2.5 s · Hook (`TitleCard` or Vibe Motion AI Poster)**: Open with a bold `TitleCard` OR a custom text-free AI hero render animated with `vibe` (`float_3d`, `beat_pulse`, `light_leak`, `embers`, `kinetic_title`) — never a login screen or raw loading spinner. See [Vibe Motion](../vibe-motion.md).
2. **2.5–12 s · Hero Workflow**: Real footage framed inside `edit.backdrop` (`dusk` or brand-matched gradient, supported in both single-source and multi-scene `Scene::Clip` modes). For detailed pointer/camera/spotlight/PiP sequences, pre-render the single-source UI walkthrough with `edit.camera` (`1.3–1.6`, 2.5D tilt ±4°–6°, `motion_blur: 0.55`), `edit.spotlights`, and `edit.insets`, then stitch it cleanly into `edit.sources` (`edit.scenes` lints if single-source overlays are mixed directly). (Never fake actual UI proof shots.)
3. **12–28 s · Feature Beats**: 2–3 focused beats separated by `whip_pan` or `zoom_through` transitions, highlighted with `LowerThird` feature labels and `caption_style: "karaoke"` or `"pill"` (`caption_position: "auto"`, `caption_theme: "auto"`).
4. **28–33 s · Closing (`OutroCard`)**: Headline + CLI/URL CTA pill + `fade_out_ms: 400`.

## Audio, Iteration & Blind Audit
- Enable `edit.sound.sfx` (`clicks: true`, `keystrokes: true`, `transitions: true`, `gain: 0.4`) and optional `edit.sound.bgm` (`duck_db: -14.0`, `fade_in_ms: 300`, `fade_out_ms: 600`).
- Iterate quickly with `stagecut render --start-ms/--end-ms` or `stagecut project render launch.otiod --dirty-only`.
- After full encoding, run `stagecut audit launch.mp4 --json` (verify zero cadence stutter, zero flash frames, `-18..-13 LUFS`, zero clipping) plus a **Pass A muted script-blind review** (`stagecut review-sheet launch.mp4 --blind`, `stagecut review-strip`).
- If exporting a 9:16 social cut alongside 16:9 YouTube, generate a second screenplay using `render.preset: "douyin"` / `"shorts"` and `caption_style: "bold_pop"`.
