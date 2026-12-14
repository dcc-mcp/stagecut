# Director Editing Craft, Camera Choreography & Style Presets

Apply these production rules to every video so output feels directed rather than mechanically assembled.

## 1. Nine Coordinated Style Presets (`stagecut preset`)

Run `stagecut preset list --json` or `stagecut preset show <id> --json` (and `stagecut library list --json` for reusable motion components) before drafting `screenplay.json` so backdrop, accent, diagram theme, color grade, caption style, transition, and neural voice match harmoniously:

| Preset ID | Vibe & Visual Tokens | Ideal Scenarios |
| --- | --- | --- |
| `tech_dark` | `dusk` backdrop, `#4a8fff`, `midnight` diagrams, `karaoke` auto captions, `crossfade` | AI architecture explainers, SaaS launches, DCC pipelines |
| `kurzgesagt_cosmos` | `dusk`, `#fbbf24`, `cosmos` starfield, `bold_pop` captions, `zoom_through` | Astronomy, physics, popular science explainers (16:9 & 9:16) |
| `apple_clean` | `dawn` backdrop, `#2563eb`, `paper` light diagrams, dark glass `pill` captions, `slide_left` | Protocol breakdowns, PR before/afters, browser tutorials |
| `cyber_terminal` | `ocean`, `#38bdf8`, `blueprint` diagrams, `Catppuccin Mocha` terminal, `whip_pan`, keycaps | CLI installs, SDK quickstarts, API debugging |
| `cinematic_vlog` | `cinematic_teal_orange` look, grain + vignette, `BlurFill`, `KenBurns`, `whip_pan` | Travel vlogs, behind-the-scenes studio reels |
| `wechat_friends_vlog` | Full-bleed 1080p BT.709, `mobile_bright_film` 3D LUT (+0.4 EV lift), `film_burn_leak` | WeChat Moments, WeCom sharing, bright mobile OLED vlogs |
| `valorant_stylized` | Kuwahara brushwork, Sobel obsidian ink, 45° halftones, `valorant_graphic` LUT, `diagonal_slash` | Stylized game-art montages, high-energy reels, graphic teasers |
| `douyin_viral` | `1080×1920`, `#facc15`, `bold_pop` (kinetic active-word scale), beat-cut transitions | Douyin, TikTok, YouTube Shorts high-retention cuts |
| `vibe_poster` | `dusk`, `#38bdf8`, `float_3d` + `beat_pulse` + `light_leak` + `embers` + `glitch_split` | AI art openers, hype trailers, creative explainer hooks |

- Combine **AI-generated visual hooks + Vibe Motion** (`references/vibe-motion.md`) on creative openers and transitions, while keeping software/CLI/PR proof scenes strictly authentic.

## 2. Visual Rhythm & Retention Guardrails

- **The 2-Second Hook Rule**: Never open on silence or an empty desktop. Open with a punchy question (`TitleCard` `"什么是 XXX？"` with `ease_out_expo`), an outcome proof shot, or a `DiffCard`.
- **No Static Dead Frames (>3.5 s)**: Every visual hold longer than ~3 seconds must carry intentional motion — camera zoom/2.5D tilt, `KenBurns` drift, animated `Diagram` packet/orbit sweep (plus automatic camera micro-zoom), animated `wipe_slider`, or active typing/cursor flow.
- **Audio-First Auto-Pacing (`stagecut narrate`)**: For any narrated piece, write natural conversational `voiceover` lines **first**, run `stagecut narrate` to measure real neural TTS speech durations, and let StageCut expand scene durations automatically (`speech_ms + lead_ms + pad_ms`) — never truncate spoken words mid-sentence.
- **Three-Layer Sound Hierarchy**:
  1. **Voiceover (`--narration`)**: lead layer at `0 dB` (`gain: 1.0`).
  2. **Tactile SFX (`edit.sound.sfx`)**: subtle clicks, keystrokes, and transition whooshes (`gain: 0.30–0.45`).
  3. **Music Bed (`edit.sound.bgm`)**: atmospheric pad or beat track ducked `-12` to `-16 dB` (`duck_db: -14.0`) whenever speech plays.

## 3. Camera, Transitions & Caption Choreography

- **UI / DCC Walkthroughs**: Use `[hold, arrive, dwell, return]` camera envelopes (`1.2×–1.8×`), subtle 2.5D tilt (`tilt_x: 3–5`, `tilt_y: -4–4`), `motion_blur: 0.45–0.65`, `step` numbered badges with `arrow` pointers, and `edit.insets` PiP whenever zooming into a sidebar while another viewport mutates.
- **Transition Matching**:
  - Same-context step progression → `crossfade` (`240–300 ms`) or `slide_left` (`260 ms`).
  - Scene jump / beat drop → `whip_pan` (`220–260 ms`) or `zoom_through` (`260–320 ms`).
  - Section reset → `dip_to_black` (`360 ms`).
- **Pre-Flight & Post-Render Self-Audit**: Always run `stagecut lint` + `stagecut review-sheet` before encoding, and `stagecut audit final.mp4 --json` + `stagecut review-sheet final.mp4 --blind` (and `stagecut review-strip` on cuts/drags) **after** encoding. Fix `lint` findings (`caption_too_fast`, `static_scene_hold`, `multi_scene_ignored_overlay`, `no_camera_motion`, `silent_explainer`, `potential_secret_or_local_path`) and `audit` warnings (`cadence_mismatch`, `flash_frame`, `mid_video_black_gap`, `audio_clipping`, loudness extremes). See [Director Loop](director-loop.md).
