//! Delegate runtime lifecycle to the DCCMCP installation that owns UI control.

use std::io::{Read, Seek};
use std::process::{Command, Output, Stdio};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

fn run(args: &[&str]) -> Result<Output> {
    Command::new(dccmcp_path()?)
        .arg("--no-update-maintenance")
        .args(args)
        .output()
        .context("Run dccmcp. Install the official DCC-MCP CLI and make it available on PATH")
}

#[cfg(windows)]
fn dccmcp_path() -> Result<std::path::PathBuf> {
    // Windows searches the parent process's executable directory ahead of PATH.
    // Use the DCCMCP installation selected by the caller's PATH, then fall back
    // to standard user installation directories.
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(found) = std::env::split_paths(&path).find_map(|dir| {
        dir.join("dccmcp.exe")
            .canonicalize()
            .ok()
            .filter(|path| path.is_file())
    }) {
        return Ok(found);
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let base = std::path::PathBuf::from(local_app_data);
        for candidate in [
            base.join("dcc-mcp").join("bin").join("dccmcp.exe"),
            base.join("DCC Buddy").join("dccmcp.exe"),
        ] {
            if let Ok(resolved) = candidate.canonicalize() {
                if resolved.is_file() {
                    return Ok(resolved);
                }
            }
        }
    }
    anyhow::bail!("Cannot find dccmcp.exe on PATH or in standard installation directories")
}

#[cfg(not(windows))]
fn dccmcp_path() -> Result<&'static str> {
    Ok("dccmcp")
}

fn response(output: Output, operation: &str) -> Result<Value> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        bail!("{operation} failed ({}): {detail}", output.status);
    }
    serde_json::from_slice(&output.stdout).with_context(|| format!("Read JSON from {operation}"))
}

fn start_host() -> Result<()> {
    // Use files so the resident process cannot keep a pipe to this command open.
    let mut stdout = tempfile::tempfile().context("Stage DCC-CUA startup output")?;
    let mut stderr = tempfile::tempfile().context("Stage DCC-CUA startup errors")?;
    let status = Command::new(dccmcp_path()?)
        .args(["--no-update-maintenance", "cua", "--", "host-ensure"])
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .status()
        .context("Start the shared DCC-CUA host through dccmcp")?;
    if !status.success() {
        stdout.rewind()?;
        stderr.rewind()?;
        let mut output = Output {
            status,
            stdout: Vec::new(),
            stderr: Vec::new(),
        };
        stdout.read_to_end(&mut output.stdout)?;
        stderr.read_to_end(&mut output.stderr)?;
        response(output, "dccmcp cua -- host-ensure")?;
    }
    Ok(())
}

fn component_status() -> Result<Value> {
    response(
        run(&["--output", "json", "components", "status", "dcc-cua"])?,
        "dccmcp components status dcc-cua",
    )
}

pub fn ensure(status_only: bool, install: bool) -> Result<Value> {
    let mut component = component_status()?;
    if !status_only && component["status"] != "ready" {
        if !install {
            bail!(
                "DCC-CUA component is {}. Run stagecut ensure-cua --yes to install or repair it",
                component["status"]
            );
        }
        response(
            run(&[
                "--output",
                "json",
                "components",
                "ensure",
                "dcc-cua",
                "--yes",
            ])?,
            "dccmcp components ensure dcc-cua",
        )?;
        component = component_status()?;
        if component["status"] != "ready" {
            bail!("DCC-CUA component is {} after ensure", component["status"]);
        }
    }

    let host = if component["status"] == "ready" {
        let mut ping = run(&["cua", "--", "ping"])?;
        if !status_only && !ping.status.success() {
            start_host()?;
            ping = run(&["cua", "--", "ping"])?;
        }
        let ready = ping.status.success();
        let result = if status_only && !ready {
            serde_json::from_slice(&ping.stdout)
                .or_else(|_| response(ping, "dccmcp cua -- ping"))?
        } else {
            response(ping, "dccmcp cua -- ping")?
        };
        Some(json!({"ready": ready, "result": result}))
    } else {
        None
    };
    let runtime = host
        .as_ref()
        .and_then(|record| record["result"]["host_version"].as_str())
        .or_else(|| component["version"].as_str());
    Ok(json!({"provider": "dcc-cua", "runtime": runtime, "component": component, "host": host}))
}
