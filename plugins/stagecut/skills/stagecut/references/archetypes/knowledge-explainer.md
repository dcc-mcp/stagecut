# Archetype Playbook: Knowledge, Science & Tech Explainer (`什么是 XXX`)

Use this playbook when the user asks to explain a concept, protocol, architecture, natural phenomenon, or educational topic without existing screen footage — for example:
- `"什么是太阳系"` / `"科普一下行星轨道"`
- `"什么是 HTTP 协议"` / `"TCP 三次握手怎么工作的"`
- `"什么是 DCC-MCP"` / `"AI Agent 是怎么控制 Maya / Blender 的"`

StageCut provides pure-Rust vector animated diagrams via `Scene::Diagram` (`edit.scenes`) **paired by default with neural spoken voiceover + synchronized subtitles (`stagecut narrate`) + ducked BGM**. Never ship a silent text-only explainer when spoken narration is expected!

## Mandatory Audio-First Pipeline (Voiceover by Default)

1. Pick a coordinated style preset (`stagecut preset show kurzgesagt_cosmos --json` or `tech_dark`).
2. Write **conversational spoken `voiceover` scripts** inside every scene (`title_card`, `diagram`, `outro_card`), keeping each sentence ~12–28 Chinese chars / 8–18 English words so visuals and speech stay crisp.
3. Run `stagecut narrate screenplay.json -o narration.json --out-screenplay paced.json --json`:
   - Auto-selects the highest-quality available TTS provider: **ElevenLabs** (`ELEVENLABS_API_KEY`) → **OpenAI TTS** (`OPENAI_API_KEY` `gpt-4o-mini-tts`) → **Gemini TTS** (`GEMINI_API_KEY` / `gemini-2.5-flash-preview-tts`) → **Edge TTS** (`zh-CN-YunyangNeural` / `zh-CN-XiaoyiNeural` / `en-US-AndrewNeural` via `edge-tts` / `uvx edge-tts`) → offline `SystemTts`.
   - Applies broadcast voice mastering (85 Hz HPF, de-harsh warmth, loudness leveling, soft compressor, 15ms/25ms cosine fades), automatic phrase-level subtitle chunking (`edit.captions`), and silky lookahead+hold BGM ducking (`-14 dB` + 300ms loop crossfade).
4. Render the auto-paced screenplay with `stagecut render paced.json --narration narration.json -o out.mp4 --json` (BGM automatically ducks `-14 dB` under voiceover!).

## Recommended Story Arc

| Beat | Duration | Scene Kind | Purpose |
| --- | --- | --- | --- |
| 1. Hook | 1.6–2.2 s | `card` (`title_card`) | Bold question or concept title (`"什么是 XXX？"`) |
| 2. Visual Model | 3.5–5.5 s | `diagram` (`orbit` / `flow` / `sequence`) | Show spatial relationships, animated packets, or planetary orbits |
| 3. Deep Dive / Evolution | 3.5–5.0 s | `diagram` (`sequence` / `timeline` / `stats`) | Break down step-by-step protocol messages, history, or scale metrics |
| 4. Takeaway | 1.8–2.5 s | `card` (`outro_card`) | Crisp takeaway summary + CTA or repo link |

## Five Native Vector Diagram Kinds (`diagram.kind`)

Every `diagram` supports `theme`: `"midnight"` (default tech slate), `"cosmos"` (deep nebula + animated twinkling stars), `"blueprint"` (engineering cyan grid), or `"paper"` (warm light editorial).

1. **`flow`** — System architecture / data pipelines (`nodes` at normalized `x: 0.05..0.95, y: 0.12..0.90`, `shape: "rounded" | "circle" | "pill" | "database"`, `edges` with `step` ordering and glowing `animated_packet: true`).
2. **`sequence`** — Protocol & RPC flows (`actors` with vertical dashed lifelines + progressive horizontal `messages` with `label`, `detail`, `dashed`, and moving signal orbs). Ideal for TCP handshake, HTTP Request/Response, OAuth2, and MCP JSON-RPC.
3. **`orbit`** — Astronomical systems, atomic shells, or concentric ecosystems (`center_label`, `center_color`, `center_radius`, and `bodies` with `orbit_radius: 0.12..0.96`, `size`, `speed` revolutions/scene, `phase_deg`, optional `ring: true` for Saturn/accents). Automatically renders 2.5D elliptical orbits + depth sorting.
4. **`stats`** — Scale comparisons and KPI summaries (`layout: "bars"` for animated horizontal progress bars or `"cards"` for staggered big-number count-up KPI cards).
5. **`timeline`** — Historical evolution or sequential milestones (`steps` with `badge`, `title`, `detail`). Automatically switches from a horizontal alternating spine (`16:9`) to a mobile-friendly vertical spine (`9:16`).

## 16:9 vs 9:16 Pacing & Safe Zones

- **16:9 Tech/YouTube/Bilibili Explainer (`preset: "youtube"` or `1280×720`)**:
  - Pair `"karaoke"` or `"pill"` captions with `"caption_position": "bottom"` (all 5 diagram renderers automatically reserve the bottom caption band cleanly).
  - Add `"sfx": { "transitions": true, "gain": 0.35 }` and `"bgm"` with `"duck_db": -14.0` when pairing `--narration`.
- **9:16 Short Science/Knowledge (`preset: "douyin"` / `"tiktok"` / `"shorts"`)**:
  - Keep titles <= 10 CJK chars or 4 English words, `Orbit` <= 6 labeled bodies, `Sequence` <= 3 actors, and `Stats` <= 4 items (`cards` switches automatically to a 2-column grid).
  - Use `"caption_style": "bold_pop"` + `"caption_position": "auto"` — diagrams automatically reserve the top header space and bottom 22% platform UI zone.
  - Validate with `stagecut lint screenplay.json --platform douyin --json` and inspect `stagecut review-sheet` before encoding.

## Hybrid Upgrade Paths (`Vibe Motion`, `media-use` & `HyperFrames` / `Remotion`)

- **AI Art + Vibe Motion Hooks**: Generate clean, text-free hero artwork via whichever image generator is active (`image-generator`, Gemini `gemini-api`, `/media-use`, Flux, or `gpt-image-1`), drop it into `Scene::Image`, and attach `vibe` (`float_3d`, `light_leak`, `particles`, `kinetic_title`) to turn a still illustration into a living hook. See [Vibe Motion](../vibe-motion.md).
- **Richer Media via `/media-use`**: Need bespoke voice cloning, HeyGen Voice Turbo, talking-head avatar, custom Lyria/MusicGen music, or AI concept art illustrations? Generate assets with `/media-use` and wire them into `narration.json` (`recorded` audio), `edit.sound.bgm`, or `Scene::Image` (`ken_burns`).
- **Bespoke HTML/3D Motion via `/hyperframes`**: When a segment needs custom GSAP choreography, Three.js 3D models, Lottie animations, or animated maps beyond `flow`/`sequence`/`orbit`/`stats`/`timeline`, author that scene in HyperFrames (or Remotion), export `.mp4` or transparent `.png` overlay sequences, and stitch into `edit.sources` alongside StageCut narration, captions, and BGM. See [Ecosystem Interop](../ecosystem-interop.md).

## Example Skeletons (with `voiceover` for `stagecut narrate`)

```json
{
  "kind": "diagram",
  "duration_ms": 3800,
  "voiceover": "建立可靠连接前，客户端和服务端会通过三次握手同步初始序列号。",
  "transition_in": { "kind": "crossfade", "duration_ms": 280 },
  "diagram": {
    "kind": "sequence",
    "theme": "midnight",
    "title": "TCP 三次握手建立连接",
    "subtitle": "可靠传输前的双向序列号同步",
    "actors": [
      { "id": "client", "label": "Client", "sublabel": "浏览器 / App", "color": "#4a8fff" },
      { "id": "server", "label": "Server", "sublabel": "80 / 443 端口", "color": "#10b981" }
    ],
    "messages": [
      { "from": "client", "to": "server", "label": "1. SYN (seq=x)", "detail": "请求建立连接", "color": "#4a8fff" },
      { "from": "server", "to": "client", "label": "2. SYN-ACK (ack=x+1, seq=y)", "detail": "确认并回传初始序号", "color": "#10b981" },
      { "from": "client", "to": "server", "label": "3. ACK (ack=y+1)", "detail": "连接 ESTABLISHED，开始传数据", "color": "#f59e0b" }
    ]
  }
}
```
