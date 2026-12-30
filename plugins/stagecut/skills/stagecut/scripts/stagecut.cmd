@echo off
setlocal
if defined STAGECUT_BIN if exist "%STAGECUT_BIN%" goto env_bin

set "SCRIPT_DIR=%~dp0"
for %%I in ("%SCRIPT_DIR%..") do set "SKILL_ROOT=%%~fI"
for %%I in ("%SCRIPT_DIR%..\..\..") do set "PLUGIN_ROOT=%%~fI"
for %%I in ("%SCRIPT_DIR%..\..\..\..\..") do set "REPO_ROOT=%%~fI"

for %%R in ("%SKILL_ROOT%\runtime" "%PLUGIN_ROOT%\runtime") do (
  if exist "%%~fR\stagecut.exe" (
    set "STAGECUT_BIN=%%~fR\stagecut.exe"
    if not defined STAGECUT_FFMPEG_DIR set "STAGECUT_FFMPEG_DIR=%%~fR"
    goto run
  )
)

where stagecut.exe >nul 2>nul
if %ERRORLEVEL% equ 0 (
  set "STAGECUT_BIN=stagecut.exe"
  goto run
)

if exist "%REPO_ROOT%\runtime\stagecut-windows-x64\stagecut.exe" (
  set "STAGECUT_BIN=%REPO_ROOT%\runtime\stagecut-windows-x64\stagecut.exe"
  goto run
)

if exist "%REPO_ROOT%\target\release\stagecut.exe" (
  set "STAGECUT_BIN=%REPO_ROOT%\target\release\stagecut.exe"
  goto run
)

if exist "%USERPROFILE%\.local\stagecut\stagecut.exe" (
  set "STAGECUT_BIN=%USERPROFILE%\.local\stagecut\stagecut.exe"
  if not defined STAGECUT_FFMPEG_DIR set "STAGECUT_FFMPEG_DIR=%USERPROFILE%\.local\stagecut"
  goto run
)

if exist "%USERPROFILE%\.local\bin\stagecut.exe" (
  set "STAGECUT_BIN=%USERPROFILE%\.local\bin\stagecut.exe"
  goto run
)

echo stagecut.exe not found. Install an offline skills bundle or runtime from https://github.com/dcc-mcp/stagecut/releases, or set STAGECUT_BIN. 1>&2
exit /b 127

:env_bin
for %%I in ("%STAGECUT_BIN%") do set "STAGECUT_BIN_DIR=%%~dpI"
if not defined STAGECUT_FFMPEG_DIR if exist "%STAGECUT_BIN_DIR%avutil-60.dll" set "STAGECUT_FFMPEG_DIR=%STAGECUT_BIN_DIR%"
if not defined STAGECUT_FFMPEG_DIR if exist "%STAGECUT_BIN_DIR%lib\avutil-60.dll" set "STAGECUT_FFMPEG_DIR=%STAGECUT_BIN_DIR%lib"
if not defined STAGECUT_FFMPEG_DIR if exist "%STAGECUT_BIN_DIR%runtime\avutil-60.dll" set "STAGECUT_FFMPEG_DIR=%STAGECUT_BIN_DIR%runtime"
if not defined STAGECUT_FFMPEG_DIR if exist "%STAGECUT_BIN_DIR%..\runtime\avutil-60.dll" set "STAGECUT_FFMPEG_DIR=%STAGECUT_BIN_DIR%..\runtime"
goto run

:run
"%STAGECUT_BIN%" %*
exit /b %ERRORLEVEL%
