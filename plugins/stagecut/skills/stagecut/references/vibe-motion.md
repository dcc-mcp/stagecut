# Vibe Motion & Model-Agnostic AI Image Post-Processing

StageCut strictly separates **Truthful Evidence** from **Creative Motion Design**:

- **Real Software, CLI, PR & DCC-MCP Demos** (`record`, `record-cli`, `cua`, `Compare`): always record real interfaces and real runs; never replace actual software UI with synthetic AI illustrations.
- **Styleframe-First -> 3D / DCC Production** (`tpl_styleframe_dcc_reveal`): generate a clean, text-free target **Styleframe** image first to lock silhouette, lighting, and palette, then reconstruct and animate the actual 3D scene in **Blender / Maya / Houdini** via `dccmcp`, verify visual parity, and stitch the reveal in StageCut. See [Director Loop](director-loop.md).
- **Science Explainers, Product Hype Openers, Brand Promos & Vlog Chapter Hooks**: pair bespoke AI-generated illustrations (clean artwork, zero baked gibberish text, generous negative space) with StageCut's pure-Rust **Vibe Motion** shader/typography engine (`scene.vibe`) + neural voiceover (`stagecut narrate`), and save proven stacks into `stagecut library` (`stagecut library list --kind vibe_recipe`).

## 1. Model-Agnostic Image Generation Routing

Use whichever image model/tool is installed and authenticated in the current environment — never hardcode a single vendor:

| Available Environment Tool / Skill | How to Invoke | Best Strengths |
| --- | --- | --- |
| Built-in `image-generator` subagent (Nano Banana) | Delegate via `invoke_subagent(TypeName="image-generator")` | Zero CLI setup, fast iterative style prompts |
| `gemini-api` / `/gemini-api-cli` / `gemini-api-dev` | Imagen / Gemini multimodal image output | High-resolution posters & editorial art |
| `/media-use` (HeyGen / `mflux` / Codex) | `npx hyperframes media-use generate --type image` | Managed HyperFrames asset ledger & consistent campaigns |
| External studio API / local checkpoint | OpenAI `gpt-image-1`, Flux, SDXL / ComfyUI | Batch style consistency & custom LoRAs |

**Prompting Guardrails for Motion Readiness**:
- Explicitly request **"no text, no words, no letters, no numbers, no UI screenshots, no watermarks"** so crisp vector Chinese/English typography comes cleanly from StageCut (`kinetic_title` + `FontChain`).
- Request **30–40% negative space** (left third for 16:9 `lower_left` / `upper_left` posters, upper third + lower 22% for 9:16 portrait titles and captions).

## 2. Native Rust `vibe` Parameters (`Scene::Clip`, `Image`, `Diagram`)

Attach `"vibe": { ... }` directly inside any `clip`, `image`, or `diagram` scene:

| Field | Range / Values | Visual Effect |
| --- | --- | --- |
| `float_3d` | `0.0..=1.0` | Smooth 2.5D sinusoidal perspective tilt with automatic edge overscan (no black corners) |
| `beat_pulse` | `0.0..=1.0` | Exponential attack/decay camera punch-zoom + highlight thump synchronized to `bpm` |
| `bpm` | `40.0..=220.0` (default `120.0`) | Matches detected BGM tempo (`stagecut detect-beats`) |
| `light_leak` | `0.0..=1.0` | Dual-lobe drifting warm amber + accent anamorphic optical bloom |
| `chromatic_aberration` | `0.0..=1.0` | Radial RGB lens color fringing near corners that intensifies on beat hits |
| `particles` | `"none"`, `"dust"`, `"stars"`, `"embers"`, `"snow"` | Deterministic parallax particle depth layer with glow halos & twinkle |
| `kinetic_title` | `{ text, kicker?, position?, style?, color? }` | Staggered editorial poster typography over a subtle local readability scrim (`word_pop`, `slide_up`, `glitch_split`, `type_reveal`; positions `center`, `upper_left`, `lower_left`) |

## 3. Ready Recipes (`stagecut preset show vibe_poster`)

### A. AI Poster Hero Opener (16:9 Promo)
```json
{
  "kind": "image",
  "path": "hero-art-16x9.jpg",
  "duration_ms": 3400,
  "fit_mode": "cover",
  "ken_burns": { "kind": "zoom_in" },
  "voiceover": "当生成式视觉遇上原生运动引擎，每一帧海报都能自己呼吸。",
  "vibe": {
    "float_3d": 0.55,
    "beat_pulse": 0.65,
    "bpm": 120.0,
    "light_leak": 0.36,
    "chromatic_aberration": 0.32,
    "particles": "embers",
    "kinetic_title": {
      "kicker": "STAGECUT · VIBE ENGINE",
      "text": "AI × VIBE MOTION",
      "position": "lower_left",
      "style": "glitch_split"
    }
  }
}
```

### B. Cosmos / Science Hook (9:16 Douyin / Shorts)
```json
{
  "kind": "image",
  "path": "cosmos-9x16.jpg",
  "duration_ms": 3200,
  "fit_mode": "cover",
  "ken_burns": { "kind": "zoom_in" },
  "voiceover": "一分钟带你认识我们的宇宙家园：太阳系！",
  "vibe": {
    "float_3d": 0.45,
    "light_leak": 0.28,
    "particles": "stars",
    "kinetic_title": {
      "kicker": "COSMOS SCIENCE",
      "text": "什么是太阳系？",
      "position": "center",
      "style": "word_pop"
    }
  }
}
```
