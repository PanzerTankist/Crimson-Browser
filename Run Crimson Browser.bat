@echo off
setlocal
set "REL=%~dp0target\release\crimson-browser.exe"
set "DBG=%~dp0target\debug\crimson-browser.exe"
if exist "%REL%" (
    start "" /D "%~dp0target\release" "%REL%" %*
    exit /b 0
)
if exist "%DBG%" (
    start "" /D "%~dp0target\debug" "%DBG%" %*
    exit /b 0
)
echo Crimson Browser not built yet. Building Release...
pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\build.ps1" -Release -Run
