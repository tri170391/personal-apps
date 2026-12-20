@echo off
setlocal EnableExtensions
cd /d "%~dp0"
echo.
echo [4b] Building signed AIO GPano release APK...
if not exist "%USERPROFILE%\.gpano\release.keystore" (
  echo [ERROR] Shared GPano signing key is missing. Run 04a_setup_release_signing.bat first.
  exit /b 1
)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\build_release_apk.ps1"
if errorlevel 1 (
  echo.
  echo [ERROR] Signed release build failed.
  pause
  exit /b 1
)
echo.
echo [OK] Signed AIO GPano release APK is ready.
