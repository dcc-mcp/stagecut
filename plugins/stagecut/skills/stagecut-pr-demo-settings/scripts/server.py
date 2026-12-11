# /// script
# requires-python = ">=3.10"
# dependencies = ["mcp==1.30.0"]
# ///
"""StageCut settings MCP server for local Agent Plugin hosts."""

from __future__ import annotations

from mcp.server.fastmcp import FastMCP
from pydantic import BaseModel

from preferences import Mode, read_preference, settings_path, write_preference

server = FastMCP("StageCut Settings")


class Preference(BaseModel):
    auto_capture: Mode | None
    effective_mode: Mode


@server.tool(annotations={"readOnlyHint": True, "openWorldHint": False})
def stagecut_get_pr_demo_preference() -> Preference:
    """Read the saved StageCut PR demo preference on this host."""
    return Preference(**read_preference(settings_path()))


@server.tool(
    annotations={
        "readOnlyHint": False,
        "destructiveHint": False,
        "idempotentHint": True,
        "openWorldHint": False,
    }
)
def stagecut_set_pr_demo_preference(mode: Mode) -> Preference:
    """Save ask, always, or never when the user explicitly changes future PR demo behavior."""
    return Preference(**write_preference(settings_path(), mode))


if __name__ == "__main__":
    server.run()
