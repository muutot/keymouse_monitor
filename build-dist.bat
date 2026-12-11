@echo off
cd /d "%~dp0"
call npm run dist
if errorlevel 1 exit /b %errorlevel%
echo Desktop executable: target\release\flowdesk-desktop.exe
echo Installer: target\release\bundle\nsis\
exit /b 0
