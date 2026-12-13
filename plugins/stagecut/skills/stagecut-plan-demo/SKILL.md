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
    version: "0.6.0"
    # x-release-please-end
    search-hint: "stagecut plan demo pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-plan-demo/SKILL.md
---

# Plan a Demo

Read `stagecut profile show --json` and `stagecut preset list --json` for standing preferences and coordinated visual styles, then read the PR diff, `README.md`, or media folder context. Identify the revision and one reviewer- or viewer-visible result. Choose a matched screenshot pair or `Compare` (`wipe_slider`) scene for a static/layout change, a `record-cli` + `Terminal` scene for CLI installs, `Scene::Diagram` + spoken `voiceover` (`stagecut narrate`) for science or architecture explainers (or pair with `/hyperframes` + `/media-use` for bespoke HTML/3D motion scenes), `vlog-assemble --bgm` for multi-clip vlogs/social shorts, or a desktop/DCC recording for interactive UI flows.

Give each shot a starting state, action, and observable result. Include the fixture, target application or preset (`youtube`, `douyin`, `tiktok`, `shorts`, `pr`), sensitive areas to mask, and outcome frame. For marked screenshots, run `stagecut storyboard board.json --json` to locate arrow tips, boxes or keywords. Carry the proposed framing and action notes into the shot list. Re-identify the live control before each demonstration. Use the actual recording events for clicks and shortcut badges (or `stagecut auto-camera` to cluster clicks cleanly).
For a headless environment, name the expected input files and the revision for the desktop capture handoff. When there is no demonstrable result, name the verification reviewers can use.

Deliver a text plan when the user requests planning only.
