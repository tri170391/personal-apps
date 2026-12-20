@echo off
setlocal
cd /d "%~dp0"
echo AIO GPano cleanup
 echo.
echo 1. Build outputs only
 echo 2. Runtime builds only
 echo 3. All cleanup
 echo 0. Cancel
 echo.
choice /c 1230 /n /m "Select cleanup mode [1/2/3/0]: "
if errorlevel 4 exit /b 0
if errorlevel 3 (powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0cleanup.ps1" -All & goto done)
if errorlevel 2 (powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0cleanup.ps1" -RuntimeBuilds & goto done)
if errorlevel 1 (powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0cleanup.ps1" -BuildOutputs & goto done)
:done
set "RC=%ERRORLEVEL%"
echo.
if not "%RC%"=="0" echo [ERROR] Cleanup failed with exit code %RC%.
pause
exit /b %RC%
