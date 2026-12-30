<#
.SYNOPSIS
Builds StageCut (release) and stages runtime/stagecut-windows-x64 alongside
user-supplied LGPL 2.1 FFmpeg 8.1 shared libraries.
#>
param(
    [string]$FfmpegSourceDir = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$RuntimeDir = Join-Path $RepoRoot "runtime\stagecut-windows-x64"

if (Test-Path "$env:USERPROFILE\.cargo\bin") {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}

Push-Location $RepoRoot
try {
    cargo build --release
    $Meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    $TargetDir = $Meta.target_directory
} finally {
    Pop-Location
}

New-Item -ItemType Directory -Force -Path $RuntimeDir | Out-Null
Copy-Item -Force (Join-Path $TargetDir "release\stagecut.exe") (Join-Path $RuntimeDir "stagecut.exe")

if ($FfmpegSourceDir -and (Test-Path $FfmpegSourceDir)) {
    # Copy the complete Windows runtime directory. FFmpeg's transitive DLL set
    # can change between toolchain versions, so a handwritten allowlist can
    # produce a bundle that loads the main DLLs but fails to expose an encoder.
    Get-ChildItem -LiteralPath $FfmpegSourceDir -Filter "*.dll" -File | ForEach-Object {
        Copy-Item -Force $_.FullName (Join-Path $RuntimeDir $_.Name)
    }
}

Write-Host "Staged StageCut runtime at $RuntimeDir"
