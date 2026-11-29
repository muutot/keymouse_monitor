@echo off
cd /d "%~dp0"
if exist "target\release\keymouse-desktop.exe" (
  start "" "target\release\keymouse-desktop.exe"
  exit /b 0
)
echo Starting Tauri desktop development mode...
call npm start
exit /b %errorlevel%
