@echo off
setlocal
if defined STAGECUT_BIN (
  if exist "%STAGECUT_BIN%" (
    "%STAGECUT_BIN%" %*
    exit /b %ERRORLEVEL%
  )
)

where stagecut.exe >nul 2>nul
if %ERRORLEVEL% equ 0 (
  stagecut.exe %*
  exit /b %ERRORLEVEL%
)

set "SCRIPT_DIR=%~dp0"
for %%I in ("%SCRIPT_DIR%..\..\..\..\..") do set "REPO_ROOT=%%~fI"

if exist "%REPO_ROOT%\runtime\stagecut-windows-x64\stagecut.exe" (
  "%REPO_ROOT%\runtime\stagecut-windows-x64\stagecut.exe" %*
  exit /b %ERRORLEVEL%
)

if exist "%REPO_ROOT%\target\release\stagecut.exe" (
  "%REPO_ROOT%\target\release\stagecut.exe" %*
  exit /b %ERRORLEVEL%
)

if exist "%USERPROFILE%\.local\bin\stagecut.exe" (
  "%USERPROFILE%\.local\bin\stagecut.exe" %*
  exit /b %ERRORLEVEL%
)

echo stagecut.exe not found. Install from https://github.com/dcc-mcp/stagecut/releases or set STAGECUT_BIN. 1>&2
exit /b 127
