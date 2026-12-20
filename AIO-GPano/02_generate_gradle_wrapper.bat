@echo off
setlocal EnableExtensions
cd /d "%~dp0"
set "GRADLE_VERSION=8.9"
set "CACHE=%CD%\.build\gradle-%GRADLE_VERSION%"
if exist "gradlew.bat" (
  echo [3/4] Gradle wrapper already exists; keeping it.
  exit /b 0
)
echo.
echo [3/4] Generating the Gradle wrapper...
if not exist "%CACHE%\bin\gradle.bat" (
  if not exist "%CD%\.build" mkdir "%CD%\.build"
  powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference='Stop'; $u='https://services.gradle.org/distributions/gradle-%GRADLE_VERSION%-bin.zip'; $z='%CD%\.build\gradle-%GRADLE_VERSION%-bin.zip'; $s=$z+'.sha256'; if (!(Test-Path $s)) { Invoke-WebRequest -UseBasicParsing ($u+'.sha256') -OutFile $s }; $expected=([IO.File]::ReadAllText($s).Trim() -split '\s+')[0].ToLowerInvariant(); if (!(Test-Path $z)) { Invoke-WebRequest -UseBasicParsing $u -OutFile $z }; if ((Get-FileHash -Algorithm SHA256 $z).Hash.ToLowerInvariant() -ne $expected) { throw 'Gradle checksum mismatch' }; Expand-Archive $z '%CD%\.build' -Force"
  if errorlevel 1 exit /b 1
)
call "%CACHE%\bin\gradle.bat" wrapper --gradle-version %GRADLE_VERSION% --distribution-type bin --no-daemon
exit /b %ERRORLEVEL%
