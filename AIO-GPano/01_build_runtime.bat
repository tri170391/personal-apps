@echo off
setlocal EnableExtensions
cd /d "%~dp0"
echo.
echo [1/4] Preparing the Debian ARM64 rootfs and Android PRoot engine...
echo.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-runtime.ps1" %*
set "RESULT=%ERRORLEVEL%"
if not "%RESULT%"=="0" (
  echo.
  echo [ERROR] Runtime preparation failed with exit code %RESULT%.
  exit /b %RESULT%
)
echo.
echo [OK] Step 1 complete. Runtime artifacts are ready or valid cached artifacts were reused.
exit /b 0
