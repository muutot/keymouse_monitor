@echo off
cd /d "%~dp0"
if exist "target\release\flowdesk-desktop.exe" (
  start "" "target\release\flowdesk-desktop.exe"
  exit /b 0
)
echo Starting Tauri desktop development mode...
call npm start
exit /b %errorlevel%
