# Sharing Demo Videos on GitLab Merge Requests

- Upload `pr-demo.webm` and `cover.png` using the GitLab Project Uploads API (`POST /api/v4/projects/:id/uploads`) or drag-and-drop into the MR description editor, then embed the returned Markdown link.
- If using a dedicated `pr-demos` media branch, always pin URLs to the exact commit SHA (`/-/raw/<sha>/pr-<n>/pr-demo.webm`) rather than a mutable branch ref.
- Keep `pr-demo.webm` out of the merge request's code branch.
