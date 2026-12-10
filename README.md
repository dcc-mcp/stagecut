# StageCut

<p align="center">
  <img src="assets/icon.svg" alt="StageCut icon" width="72" height="72" />
</p>

**StageCut** (`stagecut`) is a cross-platform Rust CLI and multi-platform Agent Plugin for recording desktop, browser, and **DCC-MCP** workflows and rendering declarative JSON screenplays into verified **H.264 MP4** demos, **VP9 WebM** PR walkthroughs, and annotated PNG screenshots.

## Highlights

- **Declarative JSON Screenplays (`stagecut render`, `stagecut frame`, `stagecut schema`)**:
  - Multi-clip trimming, speed ramps (`speed > 1` with fast-forward badge), cover frame selection, and optional source audio trimming.
  - Smooth Catmull-Rom bicubic zoom/pan camera curves, cubic-bezier cursor animation with original geometric dart pointer and click rings, highlight callouts, privacy blur/mask rects, OS-aware keyboard shortcut pills, and bottom captions.
  - Timed image and PNG-sequence graphics, recorded dialogue, Edge TTS or local Piper, and multilingual UTF-8 subtitle sidecars.
- **Native Screen / Window Capture & CDP Browser Capture (`stagecut record`, `stagecut screenshot`, `stagecut encode-capture`)**:
  - Windows (DPI-aware Win32 + GDI), Linux (X11 `x11rb` with `_NET_WM_NAME` + root coordinate translation), and macOS (CoreGraphics + Screen Recording permission flow).
  - Timestamped browser frame + pointer capture helper (`capture.mjs`) for crisp deterministic web & AuroraView UI walkthroughs.
- **Standalone Screenshot Annotation (`stagecut annotate`)**:
  - Highlights, privacy redactions, and bottom caption bar with embedded DejaVu Sans font — works **without** FFmpeg installed.
- **Pull Request Demo Video Automation**:
  - Reusable GitHub Actions workflow (`dcc-mcp/stagecut/.github/workflows/pr-demo-video.yml`) renders `demo.webm` + `cover.png` on PRs and posts/updates an idempotent PR preview comment.
- **DCC-MCP Showcase Ready**:
  - `stagecut ensure-cua` checks and starts the shared DCC-CUA runtime through `dccmcp`. Pair StageCut exact-window capture with DCC-MCP typed operations and scoped UI control.
- **Replaceable LGPL 2.1 FFmpeg 8.1 Runtime**:
  - Dynamically loads FFmpeg 8.1 shared libraries at runtime with 64-bit compile guards and runtime ABI major-version checks (`avutil 60`, `avcodec 62`, `avformat 62`, `avfilter 11`, `swscale 9`).

## Install Agent Skills & Plugins

StageCut ships a canonical multi-platform Agent Plugin under [`plugins/stagecut/`](plugins/stagecut/) and is also integrated into [`dcc-mcp/dcc-mcp-agent-plugins`](https://github.com/dcc-mcp/dcc-mcp-agent-plugins):

| Platform | Install Command |
| --- | --- |
| **skills.sh** (Cursor, Windsurf, Gemini CLI, Copilot, OpenCode, Cline, Roo, Kiro, Amp) | `npx --yes skills@1.5.22 add dcc-mcp/stagecut --skill stagecut pr-demo-video dcc-demo-video --copy --yes` |
| **DCC-MCP Unified Agent Plugin** | `npx --yes skills@1.5.22 add dcc-mcp/dcc-mcp-agent-plugins --skill stagecut --copy --yes` |
| **Claude Code** | `/plugin marketplace add dcc-mcp/stagecut` → `/plugin install stagecut@stagecut` |
| **Codex** | `codex plugin marketplace add dcc-mcp/stagecut` → `codex plugin add stagecut@stagecut` |
| **CodeBuddy** | `codebuddy plugin marketplace add dcc-mcp/stagecut` → `codebuddy plugin install stagecut@stagecut` |
| **ClawHub / OpenClaw** | `npx --yes clawhub@0.24.1 install @loonghao/stagecut` |
| **npm** | `npm install @dcc-mcp/stagecut-skills` |

Included Skills:
- **`stagecut`**: Unified CLI & demo workflow router (setup, capture, screenplay render, screenshot annotate, PR demos, DCC-MCP showcases).
- **`pr-demo-video`**: Turn branch diffs into 10–30 s verified PR demo videos and embed them into GitHub PRs / GitLab MRs.
- **`dcc-demo-video`**: Pair `dccmcp` + optional `dcc-buddy` + `stagecut` for crisp DCC-MCP viewport demos and before/after comparisons.

## Share a demo

```bash
stagecut ensure-cua --status --json            # Read-only check for a UI-driven demo
stagecut render screenplay.json --json         # Writes screenplay.mp4 alongside the JSON
stagecut render screenplay.json -o demo.webm    # VP9/Opus for an explicit PR workflow
```

Omit the screenplay’s render settings to use the 1280×720 canvas at 24 fps. StageCut centers footage on the canvas while preserving its proportions. MP4 uses H.264 yuv420p, AAC for audio, and fast-start metadata for progressive playback. Set explicit render dimensions for a vertical export. Use a camera crop or zoom to preserve legibility of dense controls. Run `stagecut ensure-cua --yes` if the shared component needs installation through DCCMCP.

Add `--narration narration.json` to render speech and language-tagged `.srt` files. Use `edit.graphics` in the screenplay to place images or transparent Remotion frames over the recording. See [narration, subtitles, and graphics](plugins/stagecut/skills/stagecut/references/narration-and-graphics.md).

For tool demos and Skill publishing tutorials, use the [recording and editing checklist](plugins/stagecut/skills/stagecut/references/tool-demo-production.md).

Choose a structure for the audience and destination with the [PR, showcase, and demo reel guide](plugins/stagecut/skills/stagecut/references/demo-formats.md).

## Update StageCut

Ordinary StageCut commands report a cached update notice on stderr. The initial check and periodic refresh run in the background. Query `stagecut --version` for the current version, or run `stagecut update --check --json` for a fresh check.

Run `stagecut update --apply` after authorizing the update. It verifies the platform archive and Skill packages against the published SHA256 list before replacing an official archive installation. Matching older StageCut Skills in supported user Skill directories are refreshed with the runtime. Restart the agent to reload a Skill already in context. Package-manager installations should update through their installer.

Set `STAGECUT_NO_UPDATE_CHECK=1` to disable automatic checks. Explicit update commands still work.

## Automated PR Demo Videos in Any Repository

Add a workflow calling StageCut's reusable PR demo Action:

```yaml
name: PR Demo Video
on:
  pull_request:
    paths: ["demos/**/screenplay.json"]

jobs:
  pr-demo:
    uses: dcc-mcp/stagecut/.github/workflows/pr-demo-video.yml@v0.4.0
    with:
      screenplay_path: demos/pr-demo/screenplay.json
      cover_at_ms: 2000
      media_branch: pr-demos
      post_comment: true
    permissions:
      contents: write
      pull-requests: write
```

## Build from Source

```bash
# Build Rust CLI (zero C headers or bindgen required)
cargo build --release

# Build replaceable LGPL 2.1 FFmpeg 8.1.3 shared libraries (Linux / macOS / Windows MSYS2 CLANG64)
bash scripts/build-ffmpeg.sh ./build/ffmpeg-lgpl
export STAGECUT_FFMPEG_DIR="$PWD/build/ffmpeg-lgpl/lib"

# Verify runtime & ABI
./target/release/stagecut doctor --json
```

On Windows PowerShell with an existing FFmpeg 8.1 DLL directory:

```powershell
$env:STAGECUT_FFMPEG_DIR = "C:\path\to\ffmpeg-8.1-dlls"
.\scripts\package-runtime.ps1 -FfmpegSourceDir $env:STAGECUT_FFMPEG_DIR
```

## Verification & Tests

```bash
# Core tests (FFmpeg E2E runs automatically when STAGECUT_FFMPEG_DIR is set)
cargo test -- --nocapture

# Plugin & multi-platform skills validation
python scripts/validate_plugin.py
python scripts/package_skills.py
```

## Releases

Release Please prepares version PRs from changes merged to `main`. Merging a version PR builds and tests the platform archives, then publishes the GitHub Release and checksums. [Release workflow and recovery](docs/releasing.md)

## License & Third-Party Notices

- StageCut source code is licensed under [Apache-2.0](LICENSE).
- Agent Skill instructions (`SKILL.md`) are licensed under `MIT-0` for broad compatibility across Agent Skills registries.
- See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [sources.lock.json](sources.lock.json) for embedded DejaVu Sans font and replaceable LGPL 2.1 FFmpeg 8.1.3 dependency notices.
