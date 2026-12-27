# CLI Install & Tool Onboarding Archetype (10–35 s / README GIF)

Use when the user asks to demonstrate installing a CLI, SDK, package, or tool in a terminal, or wants a crisp README animated GIF.

## Context Grounding First
1. Read `README.md`, `Cargo.toml`, `pyproject.toml`, or `package.json` to extract the **exact** install command, package name, and verification command. Never invent flags.
2. Capture real terminal output cleanly without desktop window blur:
   ```bash
   stagecut record-cli -o session.cast --cols 96 --rows 24 --title "Install & Verify" -- <cmd> [args...]
   ```
   For multi-command onboarding, execute the documented commands in a safe test shell and record the actual interactive session, including resulting output, exit status and any generated artifact opened or independently inspected. If the shell/tool is missing, ask for the executable, script or environment after checking the project. A scripted `TerminalInput::Script` scene is an illustrative tutorial only when explicitly requested; never type or replay invented output as a runnable demo or PR proof.

## Composition Recipe
1. **Opening (`TitleCard`, 1.8 s)**: Project name, tagline, and version badge.
2. **Terminal Scene (`Scene::Terminal`)**:
   - Use `theme: "catppuccin_mocha"` (or `"github_dark"`), `chrome: true`, `cursor_blink: true`.
   - Always pass `redact_patterns` for local usernames (`C:\Users\<name>`, `/Users/<name>`), tokens, and internal hostnames.
3. **Code / Quickstart Card (`Scene::Card` → `CodeCard`)**: Highlight key 2–5 lines with `highlight_lines` and `reveal_ms`.
4. **Closing (`OutroCard`, 2.0 s)**: Show install one-liner or repo URL.

## Export Formats
- For chat/docs: `stagecut render screenplay.json -o cli-demo.mp4 --json`
- For README / GitHub Issue loop: set `render.loop_crossfade_ms: 350` and render `stagecut render screenplay.json -o cli-demo.gif --json` (width ~800–960, fps 15–20 for compact file size).
