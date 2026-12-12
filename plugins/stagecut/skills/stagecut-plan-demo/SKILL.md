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
    version: "0.5.0"
    # x-release-please-end
    search-hint: "stagecut plan demo pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-plan-demo/SKILL.md
---

# Plan a Demo

Read the PR diff and acceptance criteria. Identify the revision and one
reviewer-visible result. Choose a matched screenshot pair for a static change or
a short video for interaction, timing, CLI output, and multi-step flows.

Give each shot a starting state, action, and observable result. Include the
fixture, target application, sensitive areas to mask, and outcome frame.
For marked screenshots, run `stagecut storyboard board.json --json` to locate
arrow tips, boxes or keywords. Carry the proposed framing and action notes
into the shot list. Re-identify the live control before each demonstration.
Use the actual recording events for clicks and shortcut badges.
For a headless environment, name the expected input files and the revision for
the desktop capture handoff. When there is no demonstrable result, name the
verification reviewers can use.

Deliver a text plan when the user requests planning only.
