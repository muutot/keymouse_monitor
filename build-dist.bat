@echo off
rem ============================================================
rem  build-dist.bat: build release and assemble dist/ folder
rem  - cargo build --release
rem  - copy target\release\keymouse-monitor.exe -> dist\
rem  - copy index.html -> dist\
rem ============================================================
cd /d "%~dp0"

echo Building keymouse-monitor (release)...
cargo build --release
if errorlevel 1 (
    echo [ERROR] cargo build failed.
    exit /b 1
)

if not exist "dist" mkdir dist
copy /y "target\release\keymouse-monitor.exe" "dist\keymouse-monitor.exe"
copy /y "index.html" "dist\index.html"

echo Done: dist\keymouse-monitor.exe, dist\index.html
exit /b 0