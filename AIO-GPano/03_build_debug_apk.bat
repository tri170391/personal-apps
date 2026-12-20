@echo off
setlocal EnableExtensions
cd /d "%~dp0"
echo.
echo [4/4] Building the AIO GPano debug APK...
if not exist "gradlew.bat" (echo [ERROR] Run 02_generate_gradle_wrapper.bat first.& exit /b 1)
if not exist "vendor\oonid-pr\android\proot-engine\build.gradle.kts" (echo [ERROR] Missing upstream PRoot engine. Run 01_build_runtime.bat first.& exit /b 1)
if not exist "vendor\oonid-pr\android\proot-engine\src\main\jniLibs\arm64-v8a\libproot.so" (echo [ERROR] Missing libproot.so. Run 01_build_runtime.bat first.& exit /b 1)
if not exist "vendor\oonid-pr\android\proot-engine\src\main\jniLibs\arm64-v8a\libproot-loader.so" (echo [ERROR] Missing libproot-loader.so. Run 01_build_runtime.bat first.& exit /b 1)
if not exist "vendor\oonid-pr\android\proot-engine\src\main\jniLibs\arm64-v8a\libpr-cli.so" (echo [ERROR] Missing libpr-cli.so. Run 01_build_runtime.bat first.& exit /b 1)
if not exist "app\src\main\assets\runtime\rootfs-arm64.tar.gz.bin" (echo [ERROR] Missing Debian rootfs asset. Run 01_build_runtime.bat first.& exit /b 1)
set "SDK_ROOT=%ANDROID_HOME%"
if not defined SDK_ROOT set "SDK_ROOT=%ANDROID_SDK_ROOT%"
if not defined SDK_ROOT set "SDK_ROOT=%LOCALAPPDATA%\Android\Sdk"
if not exist "%SDK_ROOT%\platforms\android-35\android.jar" (echo [ERROR] Android SDK Platform 35 missing.& exit /b 1)
if not exist "local.properties" >local.properties echo sdk.dir=%SDK_ROOT:\=/%
call gradlew.bat assembleDebug --no-daemon
set "RESULT=%ERRORLEVEL%"
call gradlew.bat --stop >nul 2>&1
if not "%RESULT%"=="0" exit /b %RESULT%
if not exist "dist" mkdir "dist"
for /f "usebackq delims=" %%V in (`powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\get_app_version.ps1"`) do set "APP_VERSION=%%V"
if not defined APP_VERSION (echo [ERROR] Could not read versionName from app\build.gradle.kts.& exit /b 1)
copy /y "app\build\outputs\apk\debug\app-debug.apk" "dist\AIO-GPano-%APP_VERSION%-debug.apk" >nul
echo [OK] dist\AIO-GPano-%APP_VERSION%-debug.apk
