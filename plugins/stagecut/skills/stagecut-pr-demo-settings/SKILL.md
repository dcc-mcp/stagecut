---
name: stagecut-pr-demo-settings
description: >-
  Read or change StageCut’s saved PR and MR demo preference.
license: MIT-0
allowed-tools: Bash Read Write Edit
metadata:
  dcc-mcp:
    dcc: python
    layer: infrastructure
    compatibility: Windows, macOS, and Linux.
    # x-release-please-start-version
    version: "0.12.0"
    # x-release-please-end
    search-hint: "stagecut pr demo settings pull request demo"
    tags: "stagecut, pr-demo, dcc-mcp"
  openclaw:
    emoji: "🎬"
    homepage: https://github.com/dcc-mcp/stagecut/blob/main/plugins/stagecut/skills/stagecut-pr-demo-settings/SKILL.md
---

# PR Demo Settings

Use `stagecut_get_pr_demo_preference` to read the setting. Use
`stagecut_set_pr_demo_preference` with the requested mode when the user explicitly
changes their preference. Report the saved value from the result.

| Saved value | Label | After a PR or MR is opened |
| --- | --- | --- |
| `ask` | Ask each time | Offer evidence for demonstrable changes. |
| `always` | Always prepare | Prepare evidence when the runtime and inputs are available. |
| `never` | Never offer | Skip unsolicited PR demo work. |
| `null` | No choice saved | Use Ask each time. |

A direct evidence request applies to that PR. Saving a preference only changes
future offers and preparation. Publishing requires authorization.

With no MCP connection, run the bundled `scripts/preferences.py` in this skill's
directory with Python 3.10+. Both routes use the same setting on this host.

```sh
python scripts/preferences.py get
python scripts/preferences.py set MODE
```

Replace `MODE` with `ask`, `always`, or `never`. If the read fails, report that
the saved mode could not be verified. Settings are per OS user and host. A cloud
executor has its own local state.
