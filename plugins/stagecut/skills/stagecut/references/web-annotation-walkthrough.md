# Real-Web Annotated & Bilingual Walkthroughs (StageCut × GuideKit Web SDK)

Use this workflow when asked to annotate, highlight, explain, or translate a **real live webpage**
(GitHub repository or org homepages, documentation pages, SaaS dashboards, or web apps) with
Skydive-grade hand-drawn underlines, non-darkening 30° chisel highlighters, exact DOM-snapped
marching-ants marquees/lassos, and crisp borderless bilingual margin notes (`① ② ③`).

## Why `scripts/web_annotate.mjs` + `@guidekit/sdk`?

1. **Exact DOM & Text-Range Recognition (Zero Guessed Coordinates)**:
   - Bundled `@guidekit/sdk` (`scripts/guidekit-sdk/dom.mjs`) resolves real live elements via
     `getBoundingClientRect()` and exact multi-line phrases via `Range.getClientRects()`.
   - Underlines hug the exact character baselines; `marquee` and `lasso` strictly expand outward
     around true DOM element boundaries (`resolveLassoPolygonForElement`) so borders **never slice
     through icons or text**.
   - `layoutMarginNotes()` aligns margin translation notes to their source elements with automatic
     collision avoidance.
2. **1:1 2K Retina Sharpness (Zero Scaling Blur)**:
   - Captures headless Edge/Chrome (`--headless=new --force-color-profile=srgb`) at `1653×907` CSS
     × `1.5×` DPR → exact `2480×1360` physical pixels (with `prefers-color-scheme` set **before**
     navigation so light/dark `<picture>` SVGs render the right variant).
   - Paired with StageCut `render: { width: 2560, height: 1440 }` and `backdrop.padding: 40`
     (`2560 - 80 = 2480`, `1440 - 80 = 1360`), every pixel maps **1:1 unscaled** — keeping CJK and
     Latin text razor-sharp.
3. **Human-Eye-Paced Visual Rhythm**:
   - Open with `1.0–1.5 s` calm establishing view before the first mark draws.
   - Reveal **one focal unit at a time**: `0.8–1.0 s` organic stroke animation, then `2.2–3.2 s`
     comfortable reading hold for each bilingual note.
   - Scroll between sections with smooth `1.1–1.4 s` cubic ease-in-out motion so viewers track page
     context effortlessly.
   - End with a `2.0 s` clean closing hold (optionally clicking the `×` close chip on the status pill).

## End-to-End Agent Workflow

### 1. Export SDK (if running standalone without plugin scripts)

```bash
# Optional: materialize bundled `@guidekit/sdk` + `web_annotate.mjs` from the `stagecut` binary
stagecut guidekit web-sdk --out ./guidekit-web --json
```

When using the StageCut Agent Plugin, `scripts/web_annotate.mjs` and `scripts/guidekit-sdk/` are
already co-located beside `SKILL.md`.

### 2. Author a declarative `web-plan.json`

Inspect the live target page's selectors/phrases first (or dry-run with `--dry-run`), then write a
structured plan:

```json
{
  "url": "https://github.com/dcc-mcp",
  "theme": "light",
  "viewport": { "width": 1653, "height": 907, "dpr": 1.5 },
  "output_size": [2480, 1360],
  "fps": 30,
  "backdrop_preset": "dusk",
  "backdrop_padding": 40,
  "acts": [
    {
      "hold_ms": 7800,
      "caption": "1/3 · 真实网页首页 · 核心定位与中文边注",
      "status_pill": {
        "title": "GuideKit · 正在阅读页面并提炼重点",
        "detail": "真实网页 DOM/Range 精确对齐",
        "color": "#38BDF8"
      },
      "marks": [
        {
          "kind": "underline",
          "selector": "[itemprop='description']",
          "text": "open Model Context Protocol (MCP) servers and Agent Skills",
          "color": "#EA8C35",
          "at_ms": 1200,
          "duration_ms": 950
        },
        {
          "kind": "margin_note",
          "badge": 1,
          "y": 140,
          "frosted": true,
          "heading": "开源创意软件 MCP 生态",
          "body": "通过开放 MCP 协议与 Agent Skills 驱动 Maya、Blender、Houdini、Unreal 等主流创作工具。",
          "color": "#EA8C35",
          "at_ms": 2200
        }
      ]
    },
    {
      "scroll_to": {
        "selector": "article.markdown-body p",
        "text_contains": "production harness",
        "offset_y": -140
      },
      "scroll_ms": 1200,
      "hold_ms": 8500,
      "caption": "2/3 · 30° 斜口荧光笔与右侧中文对照解读",
      "status_pill": {
        "title": "GuideKit · 正在对照英文生成中文边注",
        "color": "#38BDF8"
      },
      "marks": [
        {
          "kind": "chisel_highlighter",
          "selector": "article.markdown-body p",
          "text": "The production harness for creative software — built on MCP, engineered to amplify stronger models.",
          "color": "#FACC15",
          "at_ms": 400,
          "duration_ms": 1000
        },
        {
          "kind": "margin_note",
          "badge": 2,
          "anchor_selector": "article.markdown-body p",
          "anchor_text": "production harness",
          "heading": "定位：创意软件的生产级 Harness",
          "body": "以 1+1>2 工程底座放大强模型能力，转化为可控、可检查的真实 DCC 操作。",
          "color": "#D97706",
          "at_ms": 1400
        }
      ]
    },
    {
      "scroll_to": {
        "selector": ".pinned-item-list-item",
        "text_contains": "dcc-mcp-core",
        "offset_y": -160
      },
      "scroll_ms": 1300,
      "hold_ms": 6200,
      "caption": "3/3 · DOM 精准框选仓库卡片 · 点击 × 独立关闭胶囊",
      "status_pill": {
        "title": "GuideKit · 已精准框选旗舰仓库卡片",
        "detail": "点击右侧 × 可单独关闭胶囊",
        "color": "#22C55E"
      },
      "dismiss_pill_at_ms": 3800,
      "marks": [
        {
          "kind": "marquee",
          "selector": ".pinned-item-list-item",
          "text_contains": "dcc-mcp-core",
          "label": "DOM EXACT · dcc-mcp-core",
          "badge_pos": "top-left",
          "padding": 6,
          "color": "#2563EB",
          "at_ms": 350
        },
        {
          "kind": "lasso",
          "selectors": [
            ".pinned-item-list-item:nth-of-type(3)",
            ".pinned-item-list-item:nth-of-type(4)"
          ],
          "label": "DOM LASSO · MAYA & BLENDER",
          "badge_pos": "left-margin",
          "padding": 7,
          "color": "#EA8C35",
          "at_ms": 1100
        },
        {
          "kind": "margin_note",
          "badge": 3,
          "anchor_selector": ".pinned-item-list-item",
          "anchor_text": "dcc-mcp-core",
          "heading": "核心底座与旗舰适配器",
          "body": "精准 DOM 外扩框选零切图标，完整覆盖网关核心与主力 DCC 适配器。",
          "color": "#2563EB",
          "at_ms": 1500
        }
      ]
    }
  ]
}
```

### 3. Capture, Auto-Camera Direct, Lint, Render & Visually Verify

```bash
# 1. Capture deterministic 2K raw clip + exact DOM focus track + base screenplay
node scripts/web_annotate.mjs web-plan.json \
  -o raw_2k.mp4 \
  --focus-track focus.json \
  --screenplay screenplay.json \
  --review-dir ./raw-review \
  --json

# 2. Direct with real `stagecut auto-camera --focus-track` (prevents cropping right-margin notes!)
stagecut auto-camera screenplay.json --focus-track focus.json --spotlight --zoom 1.22 --response-ms 560 -o directed.json --json

# 3. Validate, lint (0 warnings), render 2K Studio Backdrop MP4, and inspect 1:1 review frames
stagecut validate directed.json --json
stagecut lint directed.json --json
stagecut render directed.json -o final_2k.mp4 --json
stagecut review-sheet final_2k.mp4 -o review_sheet.png --blind --json
```

## Camera & Spotlight Rules for Bilingual Web Walkthroughs

- **Always feed `--focus-track`** (auto-generated by `web_annotate.mjs`) to `stagecut auto-camera`.
  Never hand-write arbitrary zoom keyframes on wide English+Chinese split pages without checking
  that the right-margin Chinese notes remain 100% inside the zoomed viewport.
- **Avoid giant full-width blurred spotlights on bright white pages**: StageCut's spotlight engine
  applies an adaptive cool-slate editorial veil on light UIs with a crisp inner aperture rim, and
  `auto-camera --spotlight` automatically restricts spotlights to genuine isolated details
  (`<= 35%` viewport area, `blur: 0.0`, `dim: 0.18`, `feather: 64.0`, `vignette: 0.08`).
- **Position marquee badges into free whitespace**: use `"badge_pos": "top-left" | "top-right" | "bottom-right" | "left-margin"` so dimension pills never collide with adjacent lines or cards.
- **Always visually verify**: inspect `review_sheet.png` plus at least one 1:1 native-pixel crop of
  the Chinese margin notes and marquee borders before delivering.
