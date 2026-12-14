# StageCut Editable Project Architecture & Extensible Effect Engine

StageCut is designed as an **agent-first, non-linear video editing runtime** that serves both autonomous AI coding/creative agents (via deterministic CLI & JSON contracts) and future visual NLE editors (such as CapCut-style timeline UIs).

## 1. OpenTimelineIO (`.otiod`) Editable Project Bundle

Single-pass `screenplay.json` files remain fully supported for quick renders and CI workflows. For multi-turn iteration, partial re-renders, undo/redo, and visual editor interoperability, StageCut introduces pure-Rust **OpenTimelineIO (OTIO v0.17+)** `.otiod` bundles (`src/otio.rs`):

```text
project.otiod/
├── version.txt                 # OTIO bundle format version (1.0.0)
├── content.otio                # Canonical OTIO JSON (Timeline.1 -> Stack.1 -> Track.1 -> Clip.2 / Transition.1)
├── media/                      # Local or relative source clips, images, and audio assets
├── luts/                       # Standard Iridas .cube 3D LUT files
├── overlays/                   # Motion graphics, alpha PNG sequences, or subtitle assets
├── .stagecut_history.jsonl     # Append-only immutable command & snapshot undo log
└── .stagecut_cache/            # Content-addressed intermediate render cache
```

### Standard Track Roles

| Track | OTIO Kind | `metadata.stagecut.role` | Purpose |
| --- | --- | --- | --- |
| `V1` | `Video` | `primary_video` | Primary video/image/generator clips, `LinearTimeWarp.1` speed warps, and `Transition.1` items |
| `V2` | `Video` | `motion_graphics` | Timed motion cards (`TitleCard`, `OutroCard`, `LowerThird`, `VlogStamp`, `CodeCard`, `DiffCard`) |
| `V3` | `Video` | `captions_callouts` | Timed captions, animated callouts, and chapter/spotlight markers |
| `FX1` | `Video` | `adjustment_grade` | Global `stagecut.color_grade.v1` (3D LUT/tone/halation), `stagecut.stylize.v1`, and `stagecut.backdrop.v1` |
| `A1` | `Audio` | `audio_bgm` | BGM, procedural SFX, and automatic voiceover sidechain ducking mix (`stagecut.audio_mix.v1`) |

### Bidirectional `Screenplay` <-> `Timeline` Bridge

- `stagecut project init demo.otiod --from-screenplay screenplay.json` converts any existing screenplay into a multi-track `.otiod` project.
- `stagecut project export-screenplay demo.otiod -o screenplay.json` exports the edited timeline back into an executable screenplay ready for `validate`, `lint`, `review-sheet`, `frame`, or `render`.
- Zero C++ build dependencies: the OTIO AST (`RationalTime`, `TimeRange`, `Timeline`, `Stack`, `Track`, `Clip`, `Transition`, `Effect`, `Marker`) is implemented in pure Rust so it compiles identically on Windows, macOS, Linux, and future `wasm32` visual NLE frontends.

## 2. Atomic `EditCommand` Bus & Immutable Undo History

Instead of rewriting large JSON blobs blindly, agents and visual UIs mutate `.otiod` projects via atomic `EditCommand` batches (`src/project.rs`):

- Timeline edits: `insert_clip`, `remove_clip`, `trim_clip`, `split_clip`, `set_all_transitions`
- Visual look & layout: `set_color_grade`, `set_stylize`, `toggle_effect`, `set_effect_param`, `set_layout_mode`
- Captions & audio: `upsert_caption`, `set_audio_mix`

Every `stagecut project apply-ops` call:
1. Validates OTIO v0.17+ and StageCut ID invariants before saving.
2. Increments `metadata.stagecut.revision` and persists `content.otio` atomically.
3. Appends an immutable entry (operations, inverse operations, and pre-edit snapshot) to `.stagecut_history.jsonl`.
4. Returns a `CommandReceipt` containing `revision`, `applied_ids`, `inverse_ops`, and `dirty_ranges` for downstream incremental cache invalidation.
5. Supports exact rollback via `stagecut project undo`.

Reusable templates (`TemplateSpec` / `stagecut.template.v1`) bind typed `{{slot_id}}` placeholders (`video`, `image`, `text`, `lut`, `audio`) onto `EditCommand` sequences so recurring tool demos or vlog formats can swap assets without rebuilding timelines from scratch.

## 3. Pure-Rust 3D LUT Engine & Mobile BT.709 Delivery Pipeline

### Tetrahedral `.cube` 3D LUT Interpolation (`src/effects/lut3d.rs`)

- Parses and writes standard **Iridas `.cube` 3D LUTs** (up to 65³, 33³ default).
- Evaluates colors with **exact 6-tetrahedra interpolation** (matching OpenColorIO v2 and DaVinci Resolve geometry) plus optional **ASC CDL** (`slope`, `offset`, `power`, `saturation`), intensity blending (`lut_intensity`), and warm Kodak 5219-style highlight **halation**.
- Built-in calibrated presets (usable inline via `edit.color.preset` or exported via `stagecut lut generate`):
  - `mobile_bright_film`: +0.4 EV airy midtone lift with smooth highlight roll-off and neutral-white protection, tuned for overcast camera footage viewed on mobile OLED screens (WeChat, WeCom, Xiaohongshu, Douyin).
  - `natural_cinema`: detail-preserving neutral film curve protecting whites and subtle foliage/skin tones.
  - `alpine_kodak_2383`: cool slate shadow depth with warm golden mid-highlights.
  - `golden_amber`: documentary warm golden-hour grade.
  - `valorant_graphic`: high-contrast obsidian-teal shadows with bold coral/solar-gold highlights.
  - `nordic_slate` & `identity`.

### BT.709 `1-1-1` Tagging & Optional WeChat / WeCom Bright LUT Policy

Mobile messengers (WeChat, WeCom) and iOS/Android hardware decoders frequently misinterpret untagged MP4 streams as BT.601 or compress low-bitrate video aggressively, making bright footage appear flat or dark. StageCut addresses this at two layers:

1. **Always-on encoder hygiene (`src/media/mod.rs`)**: H.264 MP4 output explicitly tags Rec.709 `1-1-1` (`color_primaries=1`, `color_trc=1`, `colorspace=1`, `color_range=1` TV) and raises offline H.264 bitrate scaling (`~4.6 Mbps` at 720p/30, `~10.4 Mbps` at 1080p/30, up to `16 Mbps` at 4K/30) with `+faststart`.
2. **Optional platform-calibrated LUT default (`--look auto`)**: In `stagecut vlog-assemble`, `--preset wechat` / `--preset wecom` / `--preset xiaohongshu` / `--preset douyin` automatically resolve `--look auto` to `mobile_bright_film`. Users can always opt out (`--look none`) or swap to any built-in preset or custom `.cube` file. Desktop/PR screen recordings (`--preset pr` and `stagecut render`) default to no LUT so UI colors stay pixel-accurate.

## 4. Stylized Shaders & CapCut-Style Transitions

- **Stylized Shader Pipeline (`src/effects/stylize.rs`)**: Rayon-parallel pure-Rust passes designed with 1:1 boundaries to future WGSL compute shaders:
  - 4-sector Kuwahara painterly brushwork (`kuwahara_radius`, `painterly_mix`)
  - Soft cel-shading tonal stepping (`cel_levels`)
  - 3×3 Sobel obsidian-navy ink contour outlines (`ink_strength`, `ink_threshold`)
  - 45° rotated graphic halftone dots in mid-shadows (`halftone_strength`)
  - Radial chromatic aberration (`chroma_aberration`) and warm film halation (`halation`)
  - Curated presets: `valorant_graphic`, `arcane_painterly`, `graphic_ink`
- **Transitions (`src/transitions.rs`)**: Full suite including `crossfade`, `dip_to_black`, `slide_left/right/up/down`, `whip_pan`, `zoom_through`, plus `film_burn_leak`, `rgb_glitch`, and `diagonal_slash`.

## 5. Ecosystem-Compatible & AI-Friendly 3-Layer Plugin Architecture

Rather than inventing an isolated proprietary plugin SDK, StageCut standardizes extensibility around three open ecosystem layers exposed through `stagecut registry --json`:

| Layer | Standard Protocol | Ecosystem Compatibility | AI & Visual NLE Contract |
| --- | --- | --- | --- |
| **Tier A · Pixel Shaders & Transitions** | **ISF (Interactive Shader Format)** + **gl-transitions** + **WGSL** (compiled via `wgpu`/`naga`) | Reuses hundreds of open community GLSL/ISF filters and gl-transitions without C++ native plugins | JSON `INPUTS` header auto-generates `EffectManifest` parameter schemas, ranges, and NLE widget hints |
| **Tier B · Motion Graphics & Titles** | **HTML/SVG** + **Lottie JSON (ThorVG)** | Compatible with LottieFiles, After Effects Bodymovin exports, and web motion blocks | Typed slot bindings (`stagecut.template.v1`) for deterministic text/color/position overrides |
| **Tier C · Heavy AI & External Pipeline Nodes** | **MCP / ONNX / ComfyUI** sidecars | Interoperates with local or remote segmentation, tracking, super-resolution, and audio/TTS models | Self-describing tool schemas + content-addressed `.stagecut_cache` pre-passes referenced inside `.otiod` |

Every built-in and future plugin effect declares an `EffectManifest` containing:
- Semantic agent guidance (`when_to_use`, `visual_effect`, `cost_tier`)
- Typed parameter schemas (`key`, `param_type`, `default`, `range`/`choices`, `description`)
- Visual NLE inspector widget hints (`slider`, `select`, `file_picker`, `toggle`, `color_picker`)
