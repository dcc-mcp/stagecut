# Sharing PR Demo Videos on GitHub

## Option 1: Reusable GitHub Actions workflow (automated per PR)

Add a thin workflow in your repository that calls StageCut's reusable PR demo workflow:

```yaml
name: PR Demo Video
on:
  pull_request:
    paths:
      - "demos/**/screenplay.json"
  workflow_dispatch:

jobs:
  render-pr-demo:
    uses: dcc-mcp/stagecut/.github/workflows/pr-demo-video.yml@v0.4.0
    with:
      screenplay_path: demos/pr-demo/screenplay.json
      cover_at_ms: 2000
      media_branch: pr-demos
      post_comment: true
    permissions:
      contents: write
      pull-requests: write
```

The workflow:
1. Installs the verified `stagecut` binary + LGPL FFmpeg 8.1 runtime.
2. Renders `demo.webm` and `cover.png`.
3. Uploads both as GitHub Actions artifacts.
4. Optionally pushes commit-pinned assets to `pr-demos` and upserts an idempotent PR comment marked with `<!-- stagecut-pr-demo -->`.

## Option 2: Direct PR comment or description

- When editing a PR in the browser, drag-and-drop `pr-demo.webm` (or `annotated.png`) directly into the Markdown box so GitHub hosts the attachment natively.
- When updating via `gh pr edit` / `gh pr comment` and a dedicated media branch is permitted, commit `cover.png` and `pr-demo.webm` to `pr-demos` and link them with **immutable commit SHA URLs**:
  - Image preview: `https://github.com/<owner>/<repo>/blob/<sha>/pr-<n>/cover.png?raw=true`
  - Video download/playback: `https://github.com/<owner>/<repo>/raw/<sha>/pr-<n>/pr-demo.webm`
- Never commit large binary video artifacts onto the PR source branch itself.
