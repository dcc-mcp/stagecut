# Product Launch Archetype (15–45 s)

Use when the user wants a high-polish product reveal, release trailer, or social announcement video.

## Narrative Spine (Value-First)
1. **0–2.5 s · Hook (`TitleCard` or Vibe Motion AI Poster)**: Open with a bold `TitleCard` OR a custom text-free AI hero render animated with `vibe` (`float_3d`, `beat_pulse`, `light_leak`, `embers`, `kinetic_title`) — never a login screen or raw loading spinner. See [Vibe Motion](../vibe-motion.md).
2. **2.5–12 s · Hero Workflow**: Real multi-source or single-source clip inside `edit.backdrop` (`dusk` or brand-matched gradient) with `chrome: {"kind": "macos"}` or `{"kind": "browser"}`, smooth `camera` zoom (`1.3–1.6`) with subtle 2.5D `tilt_x`/`tilt_y` (±4°–6°) and `motion_blur: 0.55`. (Never fake actual UI proof shots.)
3. **12–28 s · Feature Beats**: 2–3 focused beats separated by `whip_pan` or `zoom_through` transitions, highlighted with numbered step callouts (`step: 1`, `arrow: "auto"`), `LowerThird` feature labels, and `caption_style: "karaoke"` or `"pill"` (`caption_position: "auto"`, `caption_theme: "auto"`).
4. **28–33 s · Closing (`OutroCard`)**: Headline + CLI/URL CTA pill + `fade_out_ms: 400`.

## Audio & Polish
- Enable `edit.sound.sfx` (`clicks: true`, `keystrokes: true`, `transitions: true`, `gain: 0.4`) and optional `edit.sound.bgm` (`duck_db: -14.0`, `fade_in_ms: 300`, `fade_out_ms: 600`).
- If exporting a 9:16 social cut alongside 16:9 YouTube, generate a second screenplay using `render.preset: "douyin"` / `"shorts"` and `caption_style: "bold_pop"`.
