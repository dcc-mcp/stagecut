---
name: stagecut-plan-demo
description: >-
  Outline a StageCut walkthrough, before/after pair, or capture handoff. Use when asked for a plan or shot list.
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
    search-hint: "stagecut plan demo pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-plan-demo/SKILL.md
---

# Plan a Demo

Read `stagecut profile show --json`, `stagecut preset list --json`, `stagecut library list --json`, and `stagecut registry --json` for standing preferences, coordinated visual styles, reusable motion components/templates, and available effect manifests, then read the PR diff, `README.md`, or media folder context. If the user supplied a reference video, run `stagecut analyze-ref <ref.mp4> --json` first to extract its shot pacing, color mood, and beat alignment.

**Multi-Concept Pitch (Creative / Launch Briefs):** For open-ended launches or creative reels (>15 s), offer 3–4 concise distinct concept pitches so the human director can pick or merge beats before heavy recording or rendering; for targeted PR demos or when asked to "just build it", proceed directly to a single shot list.

**Context-Aware Guided Intake (Ask Only When Unclear):** If the request is broad or starts in a fresh session without clear platform, framing, or style context (e.g., "帮我做个视频" / "make a video"), ask **one concise bundled question** before drafting the shot list: (1) target platform/destination (`wechat`, `wecom`, `douyin`/`tiktok`/`shorts`, `xiaohongshu`, `youtube`, `bilibili4k`, `pr`, or custom), (2) visual framing (`fullscreen` for camera vlogs vs `studio_backdrop` for desktop/UI/DCC demos), (3) look & color grade (note that `wechat`/`wecom` vlogs optionally apply the calibrated `mobile_bright_film` 3D LUT by default via `--look auto`, or keep raw colors with `--look none`), and (4) audio/subtitles preference. Skip asking when the repository, PR diff, or user prompt already specifies these details.

Identify the revision and one reviewer- or viewer-visible result. Choose a matched screenshot pair or `Compare` (`wipe_slider`) scene for a static/layout change, a `record-cli` + `Terminal` scene for CLI installs, `Scene::Diagram` + spoken `voiceover` (`stagecut narrate`) for science or architecture explainers (or pair with `/hyperframes` + `/media-use` for bespoke HTML/3D motion scenes), `vlog-assemble --preset <platform> --look auto --bgm` for multi-clip vlogs/social shorts, an editable `.otiod` project (`stagecut project init`) when multi-turn non-linear iteration is expected, or a desktop/DCC recording for interactive UI flows.

Give each shot a starting state, action, and observable result. Include the fixture, target application or preset (`youtube`, `wechat`, `wecom`, `douyin`, `tiktok`, `shorts`, `xiaohongshu`, `bilibili4k`, `pr`), sensitive areas to mask, and outcome frame. For marked screenshots, run `stagecut storyboard board.json --json` to locate arrow tips, boxes or keywords. Carry the proposed framing and action notes into the shot list. Re-identify the live control before each demonstration. Use the actual recording events for clicks and shortcut badges (or `stagecut auto-camera` to cluster clicks cleanly).
For a software or PR demo, include the actual build/start or representative CLI command and the required real recording; ask only for unresolved executable, script, host or environment prerequisites after discovery. In headless environments, name the real input files and revision for the capture handoff; CLI-only workflows can be captured in the actual shell. When there is no demonstrable result, name the verification reviewers can use and keep the video pending rather than proposing a text-only substitute.

Deliver a text plan when the user requests planning only.
