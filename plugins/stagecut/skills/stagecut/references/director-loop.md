# Director Operating Loop — Reference Study, Styleframe-to-DCC, Persistent Polish & Blind Audit

Adopt the **Human Director + AI Technical Crew** model for product launches, complex showcases, explainers, and high-craft reels: the user sets creative vision and marks up pitches; the agent executes with real code, DCC tools, quantitative audits, and reusable motion blocks.

## 1. Study References Before Drafting (`stagecut analyze-ref`)

When the user provides a reference video — local file or online link (YouTube, Bilibili, Vimeo, direct `.mp4`) — deconstruct its editorial grammar before writing a single frame. Never attempt to defeat CAPTCHAs, anti-bot walls, paywalls, or DRM; route cleanly through the 4 sanctioned ingestion tiers:

| Tier | Reference Source | Recommended Command / Workflow |
| --- | --- | --- |
| **Tier 1 · Local Video** | Local `.mp4` / `.webm` / `.mov` | `stagecut analyze-ref ./ref.mp4 --out-sheet ./ref_shots.png --out-template ./ref_tpl.json --json` |
| **Tier 2 · Public URL (`https://`)** | Direct `.mp4`/`.webm` URL, or public YouTube / Bilibili / Vimeo link (with user-installed `yt-dlp`) | `stagecut analyze-ref "https://..." --start-ms 0 --end-ms 45000 --out-sheet ./ref_shots.png --out-template ./ref_tpl.json --json` (pass `--cookies-from-browser chrome\|edge` only when the user explicitly opts in for their own logged-in non-DRM session) |
| **Tier 3 · Visible Signed-In Desktop Browser Capture** | Any website where the user views the video in their own real Chrome/Edge window (Bilibili, YouTube, Vimeo, Frame.io, ShotGrid, WeCom) | 1. User opens and plays the target segment in their real visible Chrome/Edge window (Theater/Fullscreen recommended; user handles any login/verification directly).<br>2. Record 15–45 s via `stagecut record --window <HWND> --duration-ms 30000 -o ./ref_cap.mp4 --json`.<br>3. Analyze player region cleanly: `stagecut analyze-ref ./ref_cap.mp4 --crop x,y,w,h --auto-crop-bars --out-sheet ./ref_shots.png --out-template ./ref_tpl.json --json` |
| **Tier 4 · Zero-Download Native Multimodal URL** | Public YouTube URL with `GEMINI_API_KEY` configured | Pass the public YouTube URL directly to Gemini's native video understanding API (`file_uri`) for audio-visual narrative/camera/lighting notes without downloading, then pair with StageCut templates/library |

Extract and apply:
- **Editorial rhythm**: `pacing.hook_shot_ms`, `median_shot_ms`, `cuts_per_minute`, and `pacing_style` (`rapid_hook` / `editorial_medium` / `cinematic_slow`).
- **Visual storyboard study (`--out-sheet`)**: inspect the exported shot-by-shot midpoint sheet (`ref_shots.png`) to study camera angles, lighting contrast, typography placement, and negative space directly.
- **Color & lighting mood**: `look.palette_hex`, `theme_mode`, `temperature`, `suggested_accent`, `suggested_color_preset`, `suggested_director_preset`, and `suggested_transition`.
- **Musical cut sync**: `audio_rhythm.bpm` and `beat_aligned_cut_ratio` (if >60% of reference cuts align to beats, snap your own cuts with `stagecut detect-beats` / `vlog-assemble --bgm`).
- **Reusable scaffold**: instantiate `--out-template` directly via `stagecut template instantiate` or save it to the library via `stagecut library save`.

## 2. Multi-Concept Pitch (For Creative / Launch Pieces)

For >15 s launch films or open-ended creative briefs (skip if the user wants a fast PR cut or says "just build it"):
1. Propose **3–4 sharply distinct 4-line concept pitches** (varying hook, visual spine, and tone — e.g. *Outcome-First UI Proof*, *Styleframe-to-3D Reveal*, *Problem-to-Diff Contrast*).
2. Let the director pick, merge, or annotate beats before investing time in recording, 3D rendering, or TTS synthesis.

## 3. Styleframe-First -> DCC Reconstruction -> StageCut Finishing

Lock visual look **before** committing to full multi-scene animation or rendering:

### Path A · 3D / DCC Production (ImageGen -> Blender / Maya / Houdini -> StageCut)
1. **Generate the target Styleframe**: use whichever image generator is available (`image-generator`, `gemini-api`, `/media-use`, Flux, `gpt-image-1`) to craft a clean, text-free hero keyframe locking silhouette, lighting, camera angle, and color palette.
2. **Reconstruct & animate in real DCC**: drive **Blender** (`dcc-mcp-blender`), **Maya** (`dcc-mcp-maya`), or **Houdini** (`dcc-mcp-houdini`) to match the styleframe's camera framing, key/rim lighting, and materials, then animate real geometry/rigs/simulations at the target container FPS (`30 fps` or `60 fps` — never mix 24 fps source animation into a 60 fps container).
3. **Visual parity gate**: compare the styleframe against the live DCC viewport/render frame (optionally showcase the transformation with `Scene::Compare` or `tpl_styleframe_dcc_reveal`!).
4. **Sequence & finish in StageCut**: assemble with `stagecut template instantiate tpl_styleframe_dcc_reveal` or `.otiod` (`stagecut project`), add adaptive typography, narration (`stagecut narrate`), BGM ducking, and BT.709 delivery.

### Path B · Pure UI / Explainer Styleframe Lock
Before rendering a full timeline, export 2–3 hero frames with `stagecut frame screenplay.json --at-ms <ms> -o styleframe_<beat>.png` (opening hook, primary detail shot, closing outcome) to confirm typography scale, contrast, backdrop framing, and redaction alignment upfront.

## 4. Persistent Autonomous Polish Loop (Fast Slices + Atomic Undo)

When iterating autonomously under a quality target or time/round budget (e.g. `/goal` or multi-turn polish):
1. **Work in `.otiod` (`stagecut project`)** so every refinement is an atomic, reversible `EditCommand` batch (`apply-ops` + `undo`), never a blind rewrite of a huge JSON file.
2. **Iterate on fast time slices, not full renders**:
   - Screenplay slice: `stagecut render screenplay.json --start-ms 4000 --end-ms 7000 -o preview_beat2.mp4 --json`
   - `.otiod` dirty slice: `stagecut project render demo.otiod -o preview_dirty.mp4 --dirty-only --json` (renders only the modified dirty range ±350 ms!).
3. **Define explicit exit criteria**:
   - `stagecut validate`: zero errors.
   - `stagecut lint`: `warnings == 0` (including zero `static_scene_hold`, `multi_scene_ignored_overlay`, `caption_too_fast`, `potential_secret_or_local_path`).
   - `stagecut audit final.mp4 --json`: `ok == true` (`cadence_mismatch == false`, zero `flash_frame`, zero `mid_video_black_gap`, zero `audio_clipping`, target `-18..-13 LUFS` when narrated/scored).
   - Two-pass blind visual review passed with zero factual discrepancies against the Director Brief.

## 5. Two-Pass Post-Render Self-Review (Quantitative Audit + Blind Muted Visual Critic)

Never stop at pre-encode `review-sheet` alone. Always audit the **actual encoded `.mp4` / `.webm`**:

```bash
# 1. Automated post-render cadence, dead-frame, flash, cut & BS.1770 LUFS loudness audit
stagecut audit /abs/path/final.mp4 --json

# 2. Encoded contact sheet & high-res temporal micro-burst strips around cuts/drags/clicks
stagecut review-sheet /abs/path/final.mp4 -o /abs/path/final_sheet.png --blind --json
stagecut review-strip /abs/path/final.mp4 --at-ms 2400 --count 6 --step-ms 67 -o /abs/path/seam_strip.png --blind --json
```

Execute the **Two-Pass Blind Review** to defeat author confirmation bias:
- **Pass A · Script-Blind, Muted Visual Audit**:
  - Ideally spawn a fresh isolated review subagent (or clear screenplay details from your rubric) and hand it **ONLY** `final.mp4` (muted) + `final_sheet.png` + `seam_strip.png` — **DO NOT pass `screenplay.json` or the script**.
  - Ask purely observational questions: *What elements actually moved on screen? Where did every cut or transition happen? Did motion feel smooth or stepped/stuttery? Read every visible caption/label verbatim — is anything clipped, low-contrast, or colliding? Are any personal paths, emails, tokens, or unmasked sidebars visible?*
  - Diff Pass A's factual report against the original Director Brief. Any mismatch (e.g., an expected animation didn't actually move, a caption vanished too fast, or a transition flashed) is a real bug to fix.
- **Pass B · Audio-Visual Final Cut**:
  - Review with audio unmuted + inspect `audit.audio` (`integrated_lufs`, `sample_peak_dbfs`, `clipped_samples`, `silence_segments`). Confirm voiceover intelligibility, natural `-14 dB` BGM ducking, zero mid-sentence truncation, and tight beat-cut rhythm.

## 6. Compound Every Production Into Your Motion Library (`stagecut library` & `stagecut template`)

Never let a refined camera envelope, Vibe Motion stack, branded title/outro card, or multi-beat `.otiod` template die inside one task folder:

```bash
# Browse built-in + user (~/.stagecut/library) + project (.stagecut/library) components
stagecut library list --json
stagecut library show cam_hero_push_pull --json

# Save a proven component or stagecut.template.v1 blueprint (with optional preview PNG)
stagecut library save ./hero_opener.json --scope project --preview ./hero_preview.png --json

# Instantiate a template directly into a fresh editable .otiod project
stagecut template instantiate tpl_product_launch_3beat \
  -o ./launch.otiod \
  --var hook_media=./hook.mp4 \
  --var hero_demo=./demo.mp4 \
  --var result_clip=./result.mp4 \
  --preset youtube --json
```
