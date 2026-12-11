# PR Demo Video Workflow

For a PR with a demonstrable UI, CLI, or DCC-MCP change, use the PR Demo
Evidence skill to apply the saved preference and select the evidence format.
For headless rendering, use supplied media or record the requirements for a
desktop capture handoff.

## 1. Derive the storyboard from the PR diff

1. Inspect changed files and PR title/description (`git diff --stat origin/main...HEAD`).
2. Aim for 15–30 seconds. Hold on the real starting state, caption the changed operation, then hold on the verified result before fading out. If the PR changes recovery behavior, show the observed error and a verified retry. [Tool demo production](tool-demo-production.md)
3. Prefer an annotated before/after PNG (`stagecut annotate`) when static layout changes communicate the fix without motion.

## 2. Capture & render locally

```bash
# Option A: Capture a desktop / DCC window
stagecut record --list --json
stagecut record --window WINDOW_ID --duration-ms 15000 -o ./artifacts/raw.webm --json

# Option B: Encode a CDP browser capture
stagecut encode-capture ./artifacts/capture/manifest.json -o ./artifacts/raw.webm --json

# Review key frames before full encode
stagecut frame ./artifacts/screenplay.json --at-ms 2500 -o ./artifacts/cover.png

# Render verified VP9 WebM
stagecut render ./artifacts/screenplay.json -o ./artifacts/pr-demo.webm --json
```

## 3. Attach to the Pull Request

### Option A: Automated reusable GitHub Actions workflow (recommended for repos)

Commit or pass a screenplay bundle and call the reusable workflow from `dcc-mcp/stagecut`:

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
