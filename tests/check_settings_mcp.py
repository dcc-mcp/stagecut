"""Verify the packaged StageCut settings server against an isolated store."""

import asyncio
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

PLUGIN = Path(__file__).resolve().parents[1] / "plugins" / "stagecut"
GET = "stagecut_get_pr_demo_preference"
SET = "stagecut_set_pr_demo_preference"


async def check_mcp(config: Path) -> None:
    manifests = json.loads((PLUGIN / "mcp.json").read_text(encoding="utf-8"))
    server = manifests["mcpServers"]["stagecut-settings"]
    command = [server["command"], *server["args"]]
    command = [arg.replace("${PLUGIN_ROOT}", str(PLUGIN)) for arg in command]
    env = {**os.environ, "STAGECUT_CONFIG_DIR": str(config)}
    process = await asyncio.create_subprocess_exec(
        *command,
        cwd=PLUGIN,
        env=env,
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
    )
    assert process.stdin is not None and process.stdout is not None
    request_id = 0

    async def request(method: str, params: dict, *, notification: bool = False) -> dict:
        nonlocal request_id
        message = {"jsonrpc": "2.0", "method": method, "params": params}
        if not notification:
            request_id += 1
            message["id"] = request_id
        process.stdin.write(json.dumps(message).encode("utf-8") + b"\n")
        await process.stdin.drain()
        if notification:
            return {}
        reply = json.loads(await asyncio.wait_for(process.stdout.readline(), timeout=45))
        assert reply.get("id") == request_id and "error" not in reply, reply
        return reply["result"]

    async def call(tool: str, **arguments) -> dict:
        return await request("tools/call", {"name": tool, "arguments": arguments})

    try:
        await request("initialize", {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "stagecut-verify-settings", "version": "1.0.0"},
        })
        await request("notifications/initialized", {}, notification=True)
        tools = {tool["name"]: tool for tool in (await request("tools/list", {}))["tools"]}
        assert set(tools) == {GET, SET}
        assert tools[GET]["annotations"]["readOnlyHint"] is True
        assert tools[SET]["annotations"]["readOnlyHint"] is False

        initial = await call(GET)
        assert initial["structuredContent"] == {"auto_capture": None, "effective_mode": "ask"}
        stored = await call(SET, mode="always")
        assert stored["structuredContent"] == {"auto_capture": "always", "effective_mode": "always"}
        assert (await call(SET, mode="sometimes"))["isError"] is True
        assert (await call(GET))["structuredContent"] == stored["structuredContent"]

        cli = Path(command[-1]).with_name("preferences.py")
        readback = subprocess.check_output([sys.executable, str(cli), "get"], env=env)
        assert json.loads(readback) == stored["structuredContent"]
        subprocess.run([sys.executable, str(cli), "set", "never"], env=env, check=True)
        assert (await call(GET))["structuredContent"] == {"auto_capture": "never", "effective_mode": "never"}
    finally:
        process.stdin.close()
        try:
            await asyncio.wait_for(process.wait(), timeout=5)
        except TimeoutError:
            process.kill()
            await process.wait()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="stagecut-settings-") as scratch:
        asyncio.run(check_mcp(Path(scratch)))
    print("Verified StageCut MCP defaults, writes, validation, and shared CLI state")
