---
name: stagecut-setup
description: >-
  Check StageCut CLI, codecs, and DCC-CUA readiness for desktop capture or headless rendering in Codex Cloud or CI.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Windows, macOS, and Linux.
    # x-release-please-start-version
    version: "0.6.0"
    # x-release-please-end
    search-hint: "stagecut setup pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-setup/SKILL.md
---

# Check StageCut Setup

Run `stagecut --version` and `stagecut doctor --json` (or `python scripts/stagecut.py --ensure-runtime --json` from the `stagecut` Skill). Check `video_formats` for
the requested output. If `video_formats` is absent, verify the codec with a
short test render. In particular, the published v0.4.0 Linux bundle renders
WebM. If the CLI is missing (such as after installing a pure-text SkillHub/ClawHub
package), ask user consent and run `python scripts/stagecut.py --ensure-runtime --yes --json`
to download the verified OS/arch archive from GitHub Releases, verify
`SHA256SUMS.txt`, install into `~/.local/stagecut`, configure `STAGECUT_FFMPEG_DIR`,
and verify `doctor --json` (or use `--install-archive <path>` offline). Use the
StageCut skill's resolver if it already has a co-located `runtime/`.

- **Live desktop (recommended outside sandboxes).** Check `capture_environment`
  in `stagecut doctor --json` (or `stagecut record --list --json`). While
  StageCut degrades gracefully inside sandboxes (e.g. D3D11 WARP software
  fallback, cached GDI, and constant-framerate hold frames), sandboxed or
  headless sessions restrict GPU capture and framerate. Whenever
  `capture_environment.sandboxed` or `capture_environment.headless` is `true`,
  guide the user to run live `stagecut record` outside the sandbox in an
  unlocked native desktop session for full framerate, smooth multi-monitor
  capture, and best fidelity. Run `stagecut ensure-cua --status --json`, bind
  the project-owned DCC-CUA target, and report runtime version, PID, and HWND
  before the first application observation or input.
- **Headless Codex / CI.** With the CLI, libraries, and supplied footage,
  `validate`, `frame`, and `render` can run without a desktop. `annotate`
  needs only the CLI and a source image. Install dependencies during environment
  setup if agent-phase network access is restricted. Live recording requires
  an authorized desktop and bound target.
- **PR settings.** Codex can start the bundled settings server with `uv` and
  its Python environment. The settings skill has a Python CLI for the same host.

Report the verified capabilities and any missing dependency.
