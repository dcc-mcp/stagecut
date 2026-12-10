---
name: pr-demo-video
description: >-
  Attach a verified H.264 MP4, VP9 WebM, or annotated before/after screenshot when creating
  or updating a pull request. Use whenever submitting a PR with UI,
  CLI, web, or DCC-MCP visual changes so reviewers see real behavior directly in the PR.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Cross-platform Windows/macOS/Linux. Requires the StageCut CLI (stagecut) and optional GitHub CLI (gh) or GitLab CLI (glab) for PR comments.
    # x-release-please-start-version
    version: "0.4.0"
    # x-release-please-end
    search-hint: "PR demo video pull request video preview gif webm before after screenshot PR comment github gitlab stagecut PR演示视频 提交PR录制"
    tags: "pr-demo, pull-request, demo-video, github, gitlab, stagecut, webm, screenshot, dcc-mcp"
  openclaw:
    emoji: "🎞️"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/pr-demo-video/SKILL.md
---

# PR Demo Video — Automated Walkthroughs for Pull Requests

Attach concrete visual proof to every UI, CLI, or DCC-MCP pull request using StageCut (`stagecut`).

## 1. Decide whether the PR needs a video or screenshot

Inspect `git diff --stat` and the user-visible impact:

- **Static change** (styling, spacing, layout, icon, single render frame) → capture matched Before / After PNGs with `stagecut screenshot` and highlight/caption with `stagecut annotate`.
- **Interactive, animated, or multi-step flow**. Record a short real-tool walkthrough with StageCut. Use H.264 MP4 for a GitHub inline player or export VP9 WebM when the PR evidence calls for it.

## 2. Plan the evidence

1. Hold the starting state long enough to identify the tool and change. Leave clean time at the beginning for a brief fade-in.
2. Show the real action and caption the control name or CLI command. Use one restrained camera move when a detail is hard to read.
3. Verify the result in the real application or destination. Hold 1.5–3 seconds before fading out. Use cover time 0 for an opening fade and export a separate outcome thumbnail when needed.
4. If the PR changes an error path, show the error, the corrective step, and the verified retry with safe test data.

For the full checklist, load the StageCut skill and read its Tool Demo Production reference.

## 3. Capture, compose, and visually verify

For an interactive application demo, operate the exact target through the project DCC-CUA route. Before observing or acting, report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`. Use scoped `dccmcp ui-control` for registered DCC instances and the official DCC-CUA route for other apps. Verify the visible result before rendering.

```bash
# Check CLI readiness
stagecut doctor --json

# Record the bound target window
stagecut ensure-cua --status --json
stagecut record --list --json
stagecut record --window WINDOW_ID --duration-ms 15000 -o /abs/path/raw.webm --json

# Inspect and compile screenplay.json
stagecut inspect /abs/path/raw.webm --json
stagecut frame /abs/path/screenplay.json --at-ms 2500 -o /abs/path/cover.png
stagecut render /abs/path/screenplay.json -o /abs/path/pr-demo.mp4 --json
```

- Inspect the cover, mid-action review frames, and the rendered clip before publishing.
- Redact tokens, emails, personal bookmarks, and machine-local paths using `edit.redactions` rectangles (video) or `redactions` (screenshot).

## 4. Publish to the Pull Request

Read the host guide matching your git forge:

- **GitHub Pull Requests** (inline H.264 MP4 with `gh pr edit --attach`, or downloadable evidence): [GitHub PR video guide](references/github-pr-video.md)
- **GitLab Merge Requests**: [GitLab MR video guide](references/gitlab-mr-video.md)
