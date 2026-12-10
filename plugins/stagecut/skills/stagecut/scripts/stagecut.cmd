@echo off
setlocal
if defined STAGECUT_BIN if exist "%STAGECUT_BIN%" goto run

where stagecut.exe >nul 2>nul
if %ERRORLEVEL% equ 0 (
  set "STAGECUT_BIN=stagecut.exe"
  goto run
)

set "SCRIPT_DIR=%~dp0"
for %%I in ("%SCRIPT_DIR%..\..\..\..\..") do set "REPO_ROOT=%%~fI"

if exist "%REPO_ROOT%\runtime\stagecut-windows-x64\stagecut.exe" (
  set "STAGECUT_BIN=%REPO_ROOT%\runtime\stagecut-windows-x64\stagecut.exe"
  goto run
)

if exist "%REPO_ROOT%\target\release\stagecut.exe" (
  set "STAGECUT_BIN=%REPO_ROOT%\target\release\stagecut.exe"
  goto run
)

if exist "%USERPROFILE%\.local\bin\stagecut.exe" (
  set "STAGECUT_BIN=%USERPROFILE%\.local\bin\stagecut.exe"
  goto run
)

echo stagecut.exe not found. Install from https://github.com/dcc-mcp/stagecut/releases or set STAGECUT_BIN. 1>&2
exit /b 127

:run
"%STAGECUT_BIN%" %*
exit /b %ERRORLEVEL%
