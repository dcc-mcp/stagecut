# Releasing StageCut

## Automatic release flow

StageCut uses GitHub Actions and Release Please on `main`. Merge changes with
Conventional Commit messages. `feat:` bumps the minor version, `fix:` bumps the
patch version, and a breaking change bumps the minor version while StageCut is
at `0.x`. User-facing `docs:` changes are included because the packaged skills
are part of the release. For squash merges, keep the conventional prefix in
the PR title.

1. Release Please opens or updates a version PR with the changelog, Cargo
   versions, plugin manifests, skill frontmatter and registry manifests.
2. Review and merge the version PR. The workflow creates the tag and draft,
   then invokes the packaging workflow directly for that tag and commit.
3. The packaging workflow builds Windows x86-64, macOS arm64, and Linux
   x86-64. It extracts each candidate archive and runs the CLI and full
   FFmpeg integration tests, including MP4. The release job checks the skill
   installs, packages the plugin and skills, and assembles `SHA256SUMS.txt`.
4. The publisher uploads the complete set to the draft, verifies the asset
   names, and then publishes. Registry jobs run after the GitHub Release.

Release-related PRs also build candidate archives and run the packaging
checks. Their Actions artifacts provide a way to inspect the release bundle
before the version PR is merged.

## Credentials and distribution

- The built-in `GITHUB_TOKEN` works for the GitHub release. The repository
  setting that allows Actions to create pull requests must be enabled.
  Depending on GitHub's approval policy, a maintainer may need to start the
  checks on a token-created version PR. An optional `RELEASE_PLEASE_TOKEN`
  with repository contents and pull-request write access allows those PR
  events to start CI normally. Release packaging is called directly because
  a tag made with `GITHUB_TOKEN` does not trigger another push workflow.
  [GitHub token event rules](https://docs.github.com/en/actions/concepts/security/github_token#when-github_token-triggers-workflow-runs)
- npm publication runs when `NPM_TOKEN` is configured for the package.
  To opt into direct ClawHub, SkillHub and Smithery publishing, set the
  repository variable `STAGECUT_PUBLISH_REGISTRIES` to `true` and configure the
  respective registry credentials. The manual workflow also has a registry
  publish switch. Report missing registry credentials separately from the
  GitHub Release.

## Preview and recover

- To build a preview from a ref, run Release from Actions with the tag left
  blank. A preview creates Actions artifacts.
- If a release build fails, rerun the failed jobs. You can also dispatch
  Release with the existing `vX.Y.Z` tag to rebuild the exact tagged source.
  The publisher uploads to the draft and checks the full asset set before
  publishing. A retry for an already published tag keeps its existing files.
- To inspect what users receive, verify the release archive against
  `SHA256SUMS.txt`, extract it into a fresh directory, and run
  `stagecut --version` and `stagecut doctor --json` from the extracted runtime.
