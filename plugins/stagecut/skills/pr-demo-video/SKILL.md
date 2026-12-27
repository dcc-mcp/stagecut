---
name: pr-demo-video
description: >-
  Assess a newly opened PR or MR for StageCut evidence and use the saved preference to offer
  or prepare a video or screenshot. Use for explicit evidence requests and after submitting
  a PR with a visible UI, CLI, web, or DCC-MCP change.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Cross-platform Windows/macOS/Linux. Requires the StageCut CLI (stagecut) and optional GitHub CLI (gh) or GitLab CLI (glab) for PR comments.
    # x-release-please-start-version
    version: "0.13.0"
    # x-release-please-end
    search-hint: "PR demo video pull request video preview gif webm before after screenshot PR comment github gitlab stagecut PR演示视频 提交PR录制"
    tags: "pr-demo, pull-request, demo-video, github, gitlab, stagecut, webm, screenshot, dcc-mcp"
  openclaw:
    emoji: "🎞️"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/pr-demo-video/SKILL.md
---

# PR Demo Evidence

## 1. Assess the change and read the preference

Inspect the PR diff, base and head revisions, and any evidence already attached.
Handle an explicit evidence request as directed. After a PR or MR is opened,
assess it once per submission and stop when there is no demonstrable result.

Read `stagecut_get_pr_demo_preference`. If the MCP tool is unavailable and the
PR Demo Settings skill is installed, use its bundled Python script to read the
setting. Use Ask each time if no value can be read.

- **Ask each time.** Offer the format and name what the reviewer would see.
  Wait for the user's choice before capture.
- **Always prepare.** Prepare the appropriate evidence for review when the
  runtime and inputs are available.
- **Never offer.** Skip unsolicited evidence work.

**Preflight real execution before choosing a video.** Identify the candidate and baseline, locate the documented build/start command and a safe authorized fixture, then run the actual software or CLI and verify its version and outcome. If the needed executable, script, license/environment or launch command is missing after discovery, ask the user for that specific prerequisite. Do not publish a text-card, diff-only animation, chart, or scripted terminal recording as PR evidence; provide a concise written note or pending capture handoff instead. A real screenshot pair is appropriate for a static change, and an actual command capture is appropriate for a CLI-only change.

Choose the evidence from the user-visible impact:

- **Static change** (styling, spacing, layout, icon, single render frame) → capture matched Before / After PNGs with `stagecut screenshot` and highlight/caption with `stagecut annotate`.
- **Interactive, animated, or multi-step flow**. Record a short real-tool walkthrough with StageCut. Use H.264 MP4 for a GitHub inline player or export VP9 WebM when the PR evidence calls for it.

## 2. Plan the evidence

1. Read `stagecut profile show --json` for standing preferences and hold the starting state long enough to identify the tool and change. Use `edit.fade_in_ms` / `edit.fade_out_ms` for clean opening/closing fades.
2. For code/config changes, optionally open with a brief `DiffCard` (3–8 key lines) before transitioning into the real action; for visual/theme/layout fixes, use `Scene::Compare` (`wipe_slider` or `side_by_side`) so reviewers see the exact Before/After delta.
3. Show the real action, caption the control name or CLI command (`caption_position: "auto"`, `caption_theme: "auto"`), and use `stagecut auto-camera` or a restrained camera move when a detail is hard to read.
4. Verify the result in the real application or destination. Hold 1.5–3 seconds before fading out.
5. If the PR changes an error path, show the error, the corrective step, and the verified retry with safe test data.

For the full checklist, load the StageCut skill and read its Tool Demo Production reference.

## 3. Capture, compose, and visually verify

Use supplied verified real footage for headless rendering or real before/after images for annotation. If the executor lacks the actual software, input or authorized desktop, give the revision, fixture, actual build/launch command if known, expected result and missing prerequisite for a capture handoff. Ask the user to clarify the missing prerequisite rather than inventing a recording.

For live capture, bind the exact target through project-owned DCC-CUA. Before
observing or acting, report `provider=dcc-cua runtime=<version> pid=<PID> hwnd=<HWND>`.
Use `dccmcp cua --` or the advertised DCC `ui-control` route. Verify the visible
result before rendering. For CLI-only PRs, use `stagecut record-cli -o session.cast -- <cmd>` and render via a native `Terminal` scene.

```bash
# Check CLI readiness
stagecut doctor --json

# Record the bound target window (or CLI session via record-cli)
stagecut ensure-cua --status --json
stagecut record --list --json
stagecut record --window WINDOW_ID --duration-ms 15000 -o /abs/path/raw.webm --json

# Inspect, lint, review contact-sheet, and render
stagecut inspect /abs/path/raw.webm --json
stagecut validate /abs/path/screenplay.json --json
stagecut lint /abs/path/screenplay.json --json
stagecut review-sheet /abs/path/screenplay.json -o /abs/path/review.png --json
# When doctor advertises mp4, use pr-demo.mp4 for inline playback.
stagecut render /abs/path/screenplay.json -o /abs/path/pr-demo.webm --json
```

- Inspect the 3×3 `review.png` contact sheet (plus any specific `stagecut frame` exports) before publishing.
- Redact tokens, emails, personal bookmarks, and machine-local paths using `edit.redactions` rectangles (video), `terminal.redact_patterns`, or `redactions` (screenshot).

## 4. Publish to the Pull Request

Publish only when the user authorized the destination and approved the evidence
or explicitly requested attachment. Otherwise return the artifact paths for
review. Read the host guide matching the git forge:

- **GitHub Pull Requests** (inline H.264 MP4 with `gh pr edit --attach`, or downloadable evidence): [GitHub PR video guide](references/github-pr-video.md)
- **GitHub Releases** (automatically attach & embed demo MP4s in Release Notes via `dcc-mcp/stagecut/.github/workflows/release-demo-video.yml`): configure `video_path` or `screenplay_path` on `release: [published]`.
- **GitLab Merge Requests**: [GitLab MR video guide](references/gitlab-mr-video.md)
