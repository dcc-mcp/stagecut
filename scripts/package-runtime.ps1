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
    $dlls = @(
        "avcodec-62.dll",
        "avdevice-62.dll",
        "avfilter-11.dll",
        "avformat-62.dll",
        "avutil-60.dll",
        "swresample-6.dll",
        "swscale-9.dll",
        "libopus-0.dll",
        "libwinpthread-1.dll"
    )
    foreach ($dll in $dlls) {
        $src = Join-Path $FfmpegSourceDir $dll
        if (Test-Path $src) {
            Copy-Item -Force $src (Join-Path $RuntimeDir $dll)
        }
    }
}

Write-Host "Staged StageCut runtime at $RuntimeDir"
