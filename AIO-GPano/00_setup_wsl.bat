@echo off
setlocal EnableExtensions
cd /d "%~dp0"
echo.
echo [0/4] Setting up WSL2 build prerequisites...
echo.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup-wsl.ps1" %*
set "RESULT=%ERRORLEVEL%"
if not "%RESULT%"=="0" (
  echo.
  echo [ERROR] WSL setup failed with exit code %RESULT%.
  pause
  exit /b %RESULT%
)
echo.
echo [OK] WSL build prerequisites are ready.
echo Next: run 01_build_runtime.bat.
exit /b 0
