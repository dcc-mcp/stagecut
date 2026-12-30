<#
.SYNOPSIS
Smoke-tests a Windows StageCut runtime from an unrelated working directory.

The binary and FFmpeg runtime are intentionally staged in separate sibling
directories. This catches launcher regressions where STAGECUT_BIN is honored
but STAGECUT_FFMPEG_DIR is lost.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$StagecutBinary,

    [Parameter(Mandatory = $true)]
    [string]$RuntimeDir,

    [string]$Wrapper = (Join-Path $PSScriptRoot "..\plugins\stagecut\skills\stagecut\scripts\stagecut.cmd")
)

$ErrorActionPreference = "Stop"
$sourceBinary = (Resolve-Path -LiteralPath $StagecutBinary).Path
$sourceRuntime = (Resolve-Path -LiteralPath $RuntimeDir).Path
$wrapperPath = (Resolve-Path -LiteralPath $Wrapper).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ("stagecut-relocation-" + [guid]::NewGuid().ToString("N"))
$binDir = Join-Path $root "bin"
$runtime = Join-Path $root "runtime"
$foreign = Join-Path ([IO.Path]::GetTempPath()) ("stagecut-foreign-" + [guid]::NewGuid().ToString("N"))

try {
    New-Item -ItemType Directory -Force -Path $binDir, $runtime, $foreign | Out-Null
    Copy-Item -LiteralPath $sourceBinary -Destination (Join-Path $binDir "stagecut.exe")
    Get-ChildItem -LiteralPath $sourceRuntime -Filter "*.dll" -File |
        Copy-Item -Destination $runtime

    $oldBinary = $env:STAGECUT_BIN
    $oldFfmpeg = $env:STAGECUT_FFMPEG_DIR
    $env:STAGECUT_BIN = Join-Path $binDir "stagecut.exe"
    Remove-Item Env:STAGECUT_FFMPEG_DIR -ErrorAction SilentlyContinue
    Push-Location $foreign
    try {
        $report = & $wrapperPath doctor --json | ConvertFrom-Json
    } finally {
        Pop-Location
        if ($null -eq $oldBinary) { Remove-Item Env:STAGECUT_BIN -ErrorAction SilentlyContinue } else { $env:STAGECUT_BIN = $oldBinary }
        if ($null -eq $oldFfmpeg) { Remove-Item Env:STAGECUT_FFMPEG_DIR -ErrorAction SilentlyContinue } else { $env:STAGECUT_FFMPEG_DIR = $oldFfmpeg }
    }

    if ($report.output_formats -notcontains "mp4" -or $report.video_formats -notcontains "mp4") {
        throw "Relocated StageCut runtime did not expose MP4/OpenH264 support"
    }
    [pscustomobject]@{
        status = "passed"
        working_directory = $foreign
        output_formats = @($report.output_formats)
        video_formats = @($report.video_formats)
    } | ConvertTo-Json -Compress
} finally {
    if (Test-Path -LiteralPath $root) {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
    if (Test-Path -LiteralPath $foreign) {
        Remove-Item -LiteralPath $foreign -Recurse -Force
    }
}
