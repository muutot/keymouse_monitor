@echo off
rem ============================================================
rem  key_monitor 一键启动：从项目根目录运行后端并打开前端界面
rem  - 后端必须能看到 index.html（CWD = 项目根），否则前端打不开
rem  - 默认端口 5000，可在项目根 config.json 里改 "port"
rem ============================================================
cd /d "%~dp0"

rem 找到已构建的后端可执行文件（cargo 输出在 target\ 下，而非 dist\）
set "BIN="
if exist "dist\monitor.exe"                        (set "BIN=dist\monitor.exe")
if not defined BIN if exist "target\release\keymouse-monitor.exe" (set "BIN=target\release\keymouse-monitor.exe")
if not defined BIN if exist "target\debug\keymouse-monitor.exe"   (set "BIN=target\debug\keymouse-monitor.exe")

if not defined BIN (
  echo [错误] 未找到后端可执行文件。
  echo 请先构建：  cargo build --release
  echo 构建完成后会生成 target\release\keymouse-monitor.exe
  pause
  exit /b 1
)

echo Starting keymouse-monitor backend (%BIN%)...
start "" "%BIN%"

rem 等后端绑定端口（MongoDB 连接稍慢，留 5 秒余量）
timeout /t 5 >nul

echo Opening frontend at http://localhost:5000/
start "" "http://localhost:5000/"

exit /b
