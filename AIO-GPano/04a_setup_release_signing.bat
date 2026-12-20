@echo off
setlocal EnableExtensions
cd /d "%~dp0"
echo.
echo [4a] Checking the shared GPano release signing key...
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\setup_release_signing.ps1"
if errorlevel 1 (
  echo.
  echo [ERROR] Release signing setup failed.
  pause
  exit /b 1
)
echo.
echo [OK] Release signing key is ready.
echo Next: run 04b_build_release_apk.bat.
