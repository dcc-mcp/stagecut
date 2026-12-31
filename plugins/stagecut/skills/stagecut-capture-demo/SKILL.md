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
    version: "0.15.0"
    # x-release-please-end
    search-hint: "stagecut capture demo pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-capture-demo/SKILL.md
---

# Record a Demo

Show one operation and its observable outcome on the requested revision. Use
safe fixture data and hold on the outcome long enough for it to be read. For software/PR demos, discover the documented build/start command, run the actual target, and capture the verified operation; text-only cards, fabricated terminal output, diagrams and charts are not live evidence. If the target executable/script/environment remains unavailable after discovery, ask for it and report capture pending. The knowledge-explainer route is separate and never substitutes for software evidence.

- **Live UI capture.** Run `stagecut ensure-cua --status --json`. Bind the exact
  target using project-owned DCC-CUA. Before the first observation or input,
  report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`. Use
  `dccmcp cua --` or an advertised DCC `ui-control` route. Verify the visible
  state, match the bound window using `stagecut record --list --json`, and run
  `stagecut record --window WINDOW_ID --duration-ms 15000 -o ./raw.mp4 --json`.
- **CLI / Terminal capture.** Run `stagecut record-cli -o ./session.cast --cols 96 --rows 26 -- <command> [args...]` to record crisp ANSI terminal output into an asciinema v2 `.cast` file without window blur.
- **Knowledge / Concept Explainer.** Pick a style via `stagecut preset show`, author `edit.scenes` with pure-Rust `diagram` scenes (`flow`, `sequence`, `orbit`, `stats`, `timeline`) **plus spoken `voiceover` text per scene**, run `stagecut narrate screenplay.json -o narration.json --out-screenplay paced.json` to synthesize neural TTS & auto-pace scene holds, then render with `--narration narration.json` and ducked BGM (or pair bespoke HTML/3D visuals from `/hyperframes` and `/media-use` into `edit.sources`).
- **Multi-clip Vlog / Social assembly.** If platform/look context is missing in a fresh request, confirm the destination platform and optional LUT preference once before assembling. Run `stagecut detect-beats bgm.mp3 --json` and `stagecut vlog-assemble --input-dir ./clips --bgm bgm.mp3 --preset wecom --look auto -o ./screenplay.json --json` (`wechat`/`wecom`/`xiaohongshu`/`douyin` default `--look auto` to the calibrated `mobile_bright_film` 3D LUT; pass `--look none` to keep raw colors, or supply a custom `.cube` via `edit.color.lut_path`). For multi-turn non-linear iteration (trims, splits, LUT swaps, stylization, undo), initialize an OpenTimelineIO bundle with `stagecut project init ./edit.otiod --from-screenplay ./screenplay.json --json`.
- **Supplied footage.** Inspect it with `stagecut inspect INPUT --json`, or
  encode a supplied capture manifest with `stagecut encode-capture`. Both work
  in headless environments with the media runtime.
- **Headless without footage.** Provide the revision, fixture, action, expected
  result, and filename for desktop capture. Report recording as pending.

Read the StageCut build and update status from `doctor --json` under `runtime`.
Report `capture.runtime` from the completed take when present. A null
`update_available` means the check is inconclusive. Keep version notices out of the video.

Check codecs with `stagecut doctor --json`, inspect effect capabilities with `stagecut registry --json`, and use `stagecut schema --json` to
author a screenplay with `edit.backdrop` (Dusk/Ocean/Dawn desktop studio frame for UI/PR/DCC demos; omit backdrop for full-bleed camera vlogs), clips (or refine clicks with `stagecut auto-camera raw.json -o screenplay.json --trim-idle`), and a cover frame within the edit. Hold an already readable view. Keep navigation and its result visible together. Start with zero spotlights and avoid background blur. Use `caption_position: "auto"` and `caption_theme: "auto"`, check clearance, and use soft `"blur"` (`strength: 12–18`) for cosmetic UI redactions (`frosted`/`solid_black` strictly for secrets). Use actual source timings, redact sensitive regions, run `stagecut lint screenplay.json --json`, and inspect `stagecut review-sheet screenplay.json -o review.png --json` (plus `stagecut frame` exports) before encoding. Render BT.709 `1-1-1` H.264 MP4 when the runtime advertises `mp4`, VP9 WebM for explicit PR WebM workflows, or `.gif` for seamless README loops. Inspect the final output and report its path and revision.
