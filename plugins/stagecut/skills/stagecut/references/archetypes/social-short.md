# Social Short Archetype — Douyin / TikTok / YouTube Shorts / YouTube 16:9

Use when the user asks to cut a video for **Douyin (抖音)**, **TikTok**, **YouTube Shorts**, **Reels**, or **YouTube**.

## Platform Presets & Safe Zones
| Platform | `render.preset` | Resolution | Safe Zones to Protect |
| --- | --- | --- | --- |
| Douyin / TikTok / Shorts | `douyin` / `tiktok` / `shorts` | `1080×1920` (9:16) | Bottom **22%** (caption/description), Right **15%** (like/comment/share rail), Top **8%** (search/tabs) |
| YouTube Landscape | `youtube` | `1920×1080` (16:9) | Standard 84% title-safe margin |
| Social Square | `square` | `1080×1080` (1:1) | Standard 84% title-safe margin |

## Viral Short Structure (15–35 s)
1. **0–2 s · Scroll-Stopper Hook**: Start immediately on the strongest visual/motion clip or punchy `TitleCard` + `fade_in_ms: 200`. Never start with a blank/loading screen.
2. **Fast Beat-Synced Pacing**: Keep shots tight (`1.2–2.2 s`), use `whip_pan` / `zoom_through` transitions and optional `speed_ramp` (`start_speed: 2.0, mid_speed: 0.7, end_speed: 1.8`).
3. **Mixed-Aspect Reframing**: When vertical 9:16 consumes horizontal 16:9 clips/recordings, set `fit_mode: "blur_fill"` (full-bleed blurred motion background behind crisp centered footage) or `"cover"` (smart center crop).
4. **High-Retention Captions**: Set `edit.style.caption_style: "bold_pop"` (or `"karaoke"`), `caption_position: "auto"` (automatically lifts above the bottom 22% Douyin/TikTok dead zone), `caption_theme: "auto"`, and `caption_scale: 1.15`.

## Mandatory Social Lint Check
Always run:
```bash
stagecut lint screenplay.json --platform douyin --json
stagecut review-sheet screenplay.json -o review.png --json
```
Verify in `review.png` that neither captions nor `VlogStamp` / `Watermark` collide with the bottom 22% or right 15% UI rails.
