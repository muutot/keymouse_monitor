@echo off
rem ============================================================
rem  key_monitor 一键启动：从项目根目录运行后端并打开前端界面
rem  - 后端必须能看到 index.html（CWD = 项目根），否则前端打不开
rem  - 默认端口 5000，可在项目根 config.json 里改 "port"
rem ============================================================
cd /d "%~dp0"

echo Starting keymouse-monitor backend (dist\monitor.exe)...
start "" "dist\monitor.exe"

rem 等后端绑定端口（SQLite 默认很快，留 3 秒余量）
timeout /t 3 >nul

echo Opening frontend at http://localhost:5000/
start "" "http://localhost:5000/"

exit /b
