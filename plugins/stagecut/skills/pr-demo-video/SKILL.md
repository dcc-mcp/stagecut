---
name: pr-demo-video
description: >-
  Generate and attach a concise, verified VP9 WebM demo video or annotated before/after
  screenshot when creating or updating a pull request. Use whenever submitting a PR with UI,
  CLI, web, or DCC-MCP visual changes so reviewers see real behavior directly in the PR.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Cross-platform Windows/macOS/Linux. Requires the StageCut CLI (stagecut) and optional GitHub CLI (gh) or GitLab CLI (glab) for PR comments.
    version: "0.4.0"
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
- **Interactive / animated / multi-step flow** (UI workflow, browser interaction, DCC viewport modeling/rigging/animation, CLI progress) → record and render a **10–30 second** VP9 WebM video with `stagecut`.

## 2. Plan a tight 3–5 beat storyboard

Keep reviewer time sacred:

1. **Setup state (2 s)**: show the clean starting UI/viewport.
2. **Action beats (5–15 s)**: execute the exact flow changed by the PR; record timestamps (`source_ms`) for cursor clicks, keyboard shortcuts, and captions.
3. **Verified outcome (2–4 s)**: hold clearly on the final result; set `cover.at_ms` here so the PR preview thumbnail is immediately informative.

## 3. Capture, compose, and visually verify

For an interactive application demo, operate the exact target through the project DCC-CUA route. Before observing or acting, report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`. Use scoped `dccmcp ui-control` for registered DCC instances and the official DCC-CUA route for other apps. Verify the visible result, then render the PR output as WebM.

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
stagecut render /abs/path/screenplay.json -o /abs/path/pr-demo.webm --json
```

- Always inspect `cover.png` and 1–2 mid-action review PNGs with `read_file` before publishing.
- Redact tokens, emails, personal bookmarks, and machine-local paths using `privacy` rectangles (video) or `redactions` (screenshot).

## 4. Publish to the Pull Request

Read the host guide matching your git forge:

- **GitHub Pull Requests** (native upload, commit-pinned `pr-demos` media branch, or reusable `dcc-mcp/stagecut/.github/workflows/pr-demo-video.yml` Action): [GitHub PR video guide](references/github-pr-video.md)
- **GitLab Merge Requests**: [GitLab MR video guide](references/gitlab-mr-video.md)
