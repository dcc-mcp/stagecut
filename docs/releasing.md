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
2. Review and merge the version PR. Release Please creates the tag and
   publishes the release notes. It calls the packaging workflow directly
   for that tag and commit.
3. The packaging workflow builds Windows x86-64, macOS arm64, and Linux
   x86-64. It extracts each candidate archive and runs the CLI and full
   FFmpeg integration tests, including MP4. The release job checks the skill
   installs, packages the plugin and skills, and assembles `SHA256SUMS.txt`.
4. The publisher uploads the archives and checksum file, then checks the
   exact inventory. The demo and registry jobs follow this check. During a
   retry, only the demo MP4 and cover PNG with the configured names may
   already be present alongside the required files.

Release-related PRs also build candidate archives and run the packaging
checks. Their Actions artifacts provide a way to inspect the release bundle
before the version PR is merged.

## Credentials and distribution

- The built-in `GITHUB_TOKEN` works for the GitHub release. The repository
  setting that allows Actions to create pull requests must be enabled.
  Depending on GitHub's approval policy, a maintainer may need to start the
  checks on a token-created version PR. The optional `PERSONAL_ACCESS_TOKEN`
  lets the version PR start CI automatically. The tagging step always uses
  `GITHUB_TOKEN` so the tag push cannot start a second packaging run.
  Tags pushed manually still trigger the Release workflow.
  [GitHub token event rules](https://docs.github.com/en/actions/concepts/security/github_token#when-github_token-triggers-workflow-runs)
- npm publication runs when `NPM_TOKEN` is configured for the package.
  To opt into direct ClawHub, SkillHub and Smithery publishing, set the
  repository variable `STAGECUT_PUBLISH_REGISTRIES` to `true` and configure the
  respective registry credentials. For ClawHub alone on automatic releases,
  set `STAGECUT_PUBLISH_CLAWHUB=true` and add the `CLAWHUB_TOKEN` Actions
  secret for the publisher in `.github/clawhub-skills.json`. A manual Release
  uses its own registry switch. A requested publish fails if its registry
  credential is missing. SkillHub uses `SKILLHUB_KEY` and Smithery uses
  `SMITHERY_API_KEY`. npm remains optional and independent of this switch.

## ClawHub verification and recovery

1. Check the Release Please run for the tagged commit. A published release
   page can still have no attachments if a platform runner failed to start.
   Retry the failed build job and its dependents first. The skill bootstrapper
   needs the three runtime archives and `SHA256SUMS.txt` on the GitHub release.
2. Run `python scripts/clawhub_sync.py --dry-run` to stage the portable files
   and check each skill with the pinned CLI. A `would-publish` result is a
   preview. It does not verify that the account has publishing rights.
3. For a registry-only retry, run **Sync ClawHub Skills** from the default
   branch with the existing release tag. This uses the current publisher
   and the tagged skill files. Optionally specify one skill slug. Leave
   **publish** off for a preview, then enable it to submit the release.
   This retry leaves GitHub release assets and the other registries alone.
4. Check the status for each skill. `pending-publication` and `submitted`
   require follow-up. Confirm the public version with
   `npx --yes clawhub@0.24.1 inspect @loonghao/stagecut --version X.Y.Z --files`.
   A retry accepts an existing version only if the owner, slug, version and
   every file digest match.

## Preview and recover

- To build a preview from a ref, run Release from Actions with the tag left
  blank. A preview creates Actions artifacts.
- Before retrying a failed run, check the release and the other runs for
  that commit. If an archive needs repair, dispatch Release with the
  existing `vX.Y.Z` tag to rebuild the tagged source. This replaces
  same-named archives and the checksum file. The demo job then refreshes
  its own two assets and the corresponding section of the release notes.
- To inspect what users receive, verify the release archive against
  `SHA256SUMS.txt`, extract it into a fresh directory, and run
  `stagecut --version` and `stagecut doctor --json` from the extracted runtime.
