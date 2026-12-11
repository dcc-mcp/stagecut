# Sharing PR Demo Videos on GitHub

## Put a playable video in the PR

Render and visually verify the demo with StageCut. Use H.264 MP4 for broad
browser playback support. With a WebM-only StageCut runtime such as the
published v0.4.0 Linux bundle, render WebM and use a commit-pinned download,
or transcode it to H.264 MP4 with an available FFmpeg and verify that export
before upload. Keep the file under 10 MB for GitHub repositories
on the free plan. [GitHub attachment requirements](https://docs.github.com/en/get-started/writing-on-github/working-with-advanced-formatting/attaching-files)

Use GitHub CLI with push access to the repository. Check that
`gh pr edit --help` lists `--attach`, then append the video to the existing PR body.

```bash
gh pr edit PR_NUMBER --repo OWNER/REPO --attach ./stagecut-demo.mp4
```

To place the player in a specific section, preserve the current PR body in
`pr-body.md` and add `![](./stagecut-demo.mp4)` by itself in a paragraph.
Keep the video beside the Markdown file or use matching absolute local paths.

```bash
gh pr edit PR_NUMBER --repo OWNER/REPO --body-file ./pr-body.md --attach ./stagecut-demo.mp4
```

GitHub CLI uploads the attachment and replaces the placeholder with the
hosted URL. Leave this URL alone in its paragraph so GitHub renders a player.
Confirm the published description contains the attachment. Verify it renders as
a player on the PR, using the authorized application route if a browser is
needed. A video URL to a file committed on a media branch provides a download
link. [GitHub CLI attachment documentation](https://docs.github.com/en/github-cli/github-cli/attaching-files-with-github-cli)

If the installed CLI lacks `--attach`, use GitHub's PR editor attachment control
through the authorized browser route. When native upload is unavailable, link
the verified VP9 WebM and cover as downloadable evidence and report that the PR
uses a download link.

## Reusable workflow for downloadable evidence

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

## Media branch links

Keep videos out of the PR source branch. A dedicated `pr-demos` media branch
can store `cover.png` and `pr-demo.webm`. Use immutable commit links in the PR.

- Cover image `https://github.com/OWNER/REPO/blob/MEDIA_SHA/pr-N/cover.png?raw=true`
- Video download `https://github.com/OWNER/REPO/raw/MEDIA_SHA/pr-N/pr-demo.webm`
