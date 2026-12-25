@echo off
setlocal
cd /d "%~dp0"
set "APOTEK_API_BASE=http://127.0.0.1:8000/api"
if exist "desktop-rust\target\release\apotek-pahala-desktop.exe" (
  start "" "desktop-rust\target\release\apotek-pahala-desktop.exe"
) else (
  start "" "desktop-rust\target\debug\apotek-pahala-desktop.exe"
)
endlocal
