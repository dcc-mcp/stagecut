---
name: stagecut-capture-demo
description: >-
  Record a desktop, browser, CLI, or DCC walkthrough, or render a StageCut demo from supplied footage.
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
    search-hint: "stagecut capture demo pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-capture-demo/SKILL.md
---

# Record a Demo

Show one operation and its observable outcome on the requested revision. Use
safe fixture data and hold on the outcome long enough for it to be read.

- **Live UI capture.** Run `stagecut ensure-cua --status --json`. Bind the exact
  target using project-owned DCC-CUA. Before the first observation or input,
  report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`. Use
  `dccmcp cua --` or an advertised DCC `ui-control` route. Verify the visible
  state, match the bound window using `stagecut record --list --json`, and run
  `stagecut record --window WINDOW_ID --duration-ms 15000 -o ./raw.mp4 --json`.
- **CLI / Terminal capture.** Run `stagecut record-cli -o ./session.cast --cols 96 --rows 26 -- <command> [args...]` to record crisp ANSI terminal output into an asciinema v2 `.cast` file without window blur.
- **Knowledge / Concept Explainer.** Pick a style via `stagecut preset show`, author `edit.scenes` with pure-Rust `diagram` scenes (`flow`, `sequence`, `orbit`, `stats`, `timeline`) **plus spoken `voiceover` text per scene**, run `stagecut narrate screenplay.json -o narration.json --out-screenplay paced.json` to synthesize neural TTS & auto-pace scene holds, then render with `--narration narration.json` and ducked BGM (or pair bespoke HTML/3D visuals from `/hyperframes` and `/media-use` into `edit.sources`).
- **Multi-clip Vlog / Social assembly.** Run `stagecut detect-beats bgm.mp3 --json` and `stagecut vlog-assemble --input-dir ./clips --bgm bgm.mp3 --preset douyin -o ./screenplay.json --json`.
- **Supplied footage.** Inspect it with `stagecut inspect INPUT --json`, or
  encode a supplied capture manifest with `stagecut encode-capture`. Both work
  in headless environments with the media runtime.
- **Headless without footage.** Provide the revision, fixture, action, expected
  result, and filename for desktop capture. Report recording as pending.

Check codecs with `stagecut doctor --json` and use `stagecut schema --json` to
author a screenplay with `edit.backdrop` (Dusk/Ocean/Dawn desktop studio frame by default), clips (or refine clicks with `stagecut auto-camera raw.json -o screenplay.json --trim-idle`), and a cover frame within the edit. Pair edge/bottom targets with silky `camera` pan+zoom before using restrained spotlights (`dim: 0.24–0.34`, `blur: 4–6`, 2–4 key beats), keep `caption_position: "auto"` and `caption_theme: "auto"` for overlap-free high-contrast adaptive captions, and use soft `"blur"` (`strength: 12–18`) for cosmetic UI redactions (`frosted`/`solid_black` strictly for secrets). Use actual source timings, redact sensitive regions, run `stagecut lint screenplay.json --json`, and inspect `stagecut review-sheet screenplay.json -o review.png --json` (plus `stagecut frame` exports) before encoding. Render H.264 MP4 when the runtime advertises `mp4`, VP9 WebM for explicit PR WebM workflows, or `.gif` for seamless README loops. Inspect the final output and report its path and revision.
