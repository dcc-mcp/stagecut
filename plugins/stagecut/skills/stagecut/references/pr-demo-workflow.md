# PR Demo Video Workflow

For a PR with a demonstrable UI, CLI, or DCC-MCP change, use the PR Demo
Evidence skill to apply the saved preference and select the evidence format.
For headless environments, use verified real capture footage supplied by the user or record a desktop capture handoff; do not replace unavailable native footage with slides, text-only scenes, charts or reconstructed terminals. A CLI-only feature can be executed and captured in the available headless shell.

## 1. Derive the storyboard from the PR diff

1. Inspect changed files and PR title/description (`git diff --stat origin/main...HEAD`), determine the actual build/start or representative CLI/SDK command for candidate and baseline. Locate the authorized runtime, app or script, run it safely and confirm the version. If a needed prerequisite remains unavailable, ask the user what executable, script, environment or launch command to use; report the blocker rather than shipping a text-only video.
2. Aim for 15–30 seconds. Hold on the real starting state, caption the changed operation, then hold on the verified result before fading out. If the PR changes recovery behavior, show the observed error and a verified retry. [Tool demo production](tool-demo-production.md)
3. Capture the actual action, output, and independent verification. For DCC edits, show the native viewport/node or parameters and read back the changed result; when editability matters, save and reopen, then modify or inspect the native editable output. For CLI, show actual commands/results (and inspect generated artifacts where applicable), not script-generated terminal text. Real annotated before/after PNGs may supplement the recording or serve when the user explicitly requests screenshots for a static change. Docs-only/non-observable changes can use a concise review note.

## 2. Capture & render locally

```bash
# Option A: Capture a desktop / DCC window
stagecut record --list --json
stagecut record --window WINDOW_ID --duration-ms 15000 -o ./artifacts/raw.webm --json

# Option B: Capture a real CLI command and its actual output
stagecut record-cli -o ./artifacts/session.cast --cols 96 --rows 24 -- <cmd> [args...]

# Option C: Encode a real CDP browser capture
stagecut encode-capture ./artifacts/capture/manifest.json -o ./artifacts/raw.webm --json

# Review key frames before full encode
stagecut frame ./artifacts/screenplay.json --at-ms 2500 -o ./artifacts/cover.png

# Render verified VP9 WebM
stagecut render ./artifacts/screenplay.json -o ./artifacts/pr-demo.webm --json
```

## 3. Attach to the Pull Request

### Option A: Automated reusable GitHub Actions workflow (recommended for repos)

Commit or pass a screenplay bundle containing the verified real recording (not a purely explanatory screenplay) and call the reusable workflow from `dcc-mcp/stagecut`:

```yaml
jobs:
  pr-demo:
    uses: dcc-mcp/stagecut/.github/workflows/pr-demo-video.yml@v0.4.0
    with:
      screenplay_path: docs/demos/pr-demo/screenplay.json
      cover_at_ms: 2500
      post_comment: true
    permissions:
      contents: write
      pull-requests: write
```

The workflow renders `demo.webm` and `cover.png`, uploads workflow artifacts, optionally
pushes commit-pinned media to the `pr-demos` branch, and posts/updates an idempotent PR comment (`<!-- stagecut-pr-demo -->`).

### Option B: Direct PR attachment via GitHub / GitLab

- **GitHub**. For an inline player, render a compact H.264 MP4 and upload it with `gh pr edit --attach` or the PR editor. Keep the resulting attachment URL alone in a paragraph. Commit-pinned media links provide downloads. [GitHub CLI attachment guide](https://docs.github.com/en/github-cli/github-cli/attaching-files-with-github-cli)
- **GitLab**: Upload via GitLab's project uploads API (`POST /projects/:id/uploads`) or commit-pinned media branch and embed the returned Markdown link in the MR description.
