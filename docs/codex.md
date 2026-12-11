# StageCut in Codex and Claude Code

## Desktop and CLI

Install the StageCut plugin from its [repo marketplace](../.agents/plugins/marketplace.json).
The skills use the StageCut CLI for recording, rendering, and annotation. The
local **StageCut Settings** MCP server needs `uv` on the Codex executor's PATH.
Its first launch resolves a pinned MCP SDK and may need network access.

Try “What is my saved StageCut setting for PR demos?” or “Set StageCut PR
demos to Always prepare.” The plugin saves one value per OS user and executor.
The local settings server only reads and writes that mode. Installation of
the SDK uses the package index. The PR Demo Evidence skill applies the mode
when Codex runs the skill after opening a PR or MR.

| Mode | Behavior for a newly opened PR or MR with demonstrable changes |
| --- | --- |
| Ask each time | Offer one appropriate video or screenshot. This is the default. |
| Always prepare | Prepare a verified artifact when the inputs and runtime are available. |
| Never offer | Skip unsolicited PR demo work. Direct demo requests still apply. |

From a checkout, you can read or change the same setting independently of Codex:

```sh
python plugins/stagecut/skills/stagecut-pr-demo-settings/scripts/preferences.py get
python plugins/stagecut/skills/stagecut-pr-demo-settings/scripts/preferences.py set always
```

Settings are stored in `stagecut/pr-demo.json` under `%LOCALAPPDATA%` on Windows,
`~/Library/Application Support` on macOS, and `$XDG_CONFIG_HOME` (default
`~/.config`) on Linux. The CLI accepts an absolute `STAGECUT_CONFIG_DIR` to
read or write an isolated store. A Capture-style connected app entry for
ChatGPT Work needs its own
registered MCP service and app ID. See [OpenAI plugin packaging](https://developers.openai.com/plugins/build/plugins).

## Claude Code

Add the StageCut marketplace and install the plugin. With `uv` available on
PATH, Claude Code starts the same settings server from its installed plugin
directory. It reads the same preference as Codex on the same OS account.

```sh
claude plugin marketplace add dcc-mcp/stagecut
claude plugin install stagecut@stagecut
```

Open a new Claude Code session and invoke `/stagecut:stagecut-pr-demo-settings`
to read the saved mode or `/stagecut:pr-demo-video` to assess a pull request.
Use `claude mcp list` from a trusted project directory to check the connection.

## Codex Cloud and CI

| Available inputs | What StageCut can do |
| --- | --- |
| PR diff only | Assess evidence and plan capture. Record the exact revision, fixture, action, expected result, and missing input. |
| Supplied screenshots | Annotate and redact images with the StageCut CLI. |
| Supplied footage and screenplay | Validate, render review frames, and encode with the CLI and matching FFmpeg bundle. |
| Authorized desktop and bound target | Record on that desktop using project-owned DCC-CUA. Report the provider, runtime version, PID and HWND before the first observation or input. |

Install the CLI and verified FFmpeg release bundle during environment setup if
the agent phase has restricted internet access. Run `stagecut doctor --json`
there and confirm the needed codec. The published v0.4.0 Linux archive
renders VP9 WebM. Its doctor report predates `video_formats` and its bundled
FFmpeg has no MP4 encoder. Use WebM with this archive, or use a newer runtime
whose doctor report includes `mp4`. For an inline MP4 from legacy WebM, a
separately installed FFmpeg with H.264 and AAC support can transcode the
verified render:

```sh
ffmpeg -i demo.webm -c:v libx264 -pix_fmt yuv420p -c:a aac -movflags +faststart pr-demo.mp4
```

Verify the exported MP4 before attaching it. Provide the screenplay and source media in
the same artifact bundle, use relative paths inside the screenplay, and include
the PR commit SHA in the handoff. The [reusable GitHub Actions workflow](../.github/workflows/pr-demo-video.yml)
can render supplied media and return the video and cover as job artifacts.

For an executor with direct skill discovery, make the canonical skill folders
available under its `.agents/skills` or open their `SKILL.md` files from the
checkout. See [skill discovery](https://learn.chatgpt.com/docs/build-skills)
and [cloud environments](https://learn.chatgpt.com/codex/environments/cloud-environments).

Executor-local settings are independent. If a saved preference cannot be read,
use Ask each time and describe runtime limitations before offering a capture.

## Prompts for workflow evaluation

Use a fixture repo and synthetic media to check agent routing and results.

| Prompt or setup | Expected result |
| --- | --- |
| “What is my StageCut PR setting?” with an empty store | Reports no saved choice and an effective Ask each time. |
| “Always prepare StageCut PR demos” | Saves `always` and reports it. No capture starts. |
| A new visual PR with `never` saved | Skips unsolicited offers. A direct request can still start a demo. |
| A new motion PR with `always` and reviewable footage in CI | Prepares verified evidence without posting it. |
| A layout PR with no desktop or media | Gives a matched screenshot handoff and marks capture pending. |
| “Plan a demo for this PR” | Returns a shot list with the revision and expected outcome. |

These are repeatable skill and tool-call cases for model evaluation. OpenAI
Platform self-serve fine-tuning stops accepting new jobs on December 15, 2026.
See [OpenAI’s fine-tuning timeline](https://developers.openai.com/api/docs/deprecations#update-to-openais-self-serve-fine-tuning).
