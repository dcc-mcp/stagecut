---
name: stagecut-share-demo
description: >-
  Share a rendered StageCut demo, screenshot, or before and after pair at a named PR, MR, or destination.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Windows, macOS, and Linux.
    # x-release-please-start-version
    version: "0.14.0"
    # x-release-please-end
    search-hint: "stagecut share demo pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-share-demo/SKILL.md
---

# Share a Demo

Verify the media and confirm it shows the revision under review. Inspect the
files for sensitive regions and share the redacted outputs.

- **GitHub PR.** Use `gh pr edit --attach` when supported. Prefer H.264 MP4
  for inline playback. Preserve the existing description and append evidence.
  For a media branch, use a commit-pinned download link.
- **GitLab MR.** Upload to the project and embed the returned Markdown. For
  media on a branch, pin the link to its commit.
- **Other destination.** Use the requested format and authorized destination.

Publish only to the destination the user authorized. Check for existing evidence
before retrying. Verify the attachment or link after publishing, and provide
the local artifact paths if upload is unavailable.
