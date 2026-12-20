$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)

if (-not (Test-Path '.\gradlew.bat')) { throw 'Gradle wrapper is missing. Run 02_generate_gradle_wrapper.bat first.' }
$sdk = $env:ANDROID_HOME
if ([string]::IsNullOrWhiteSpace($sdk)) { $sdk = $env:ANDROID_SDK_ROOT }
if ([string]::IsNullOrWhiteSpace($sdk)) { $sdk = Join-Path $env:LOCALAPPDATA 'Android\Sdk' }
if (-not (Test-Path (Join-Path $sdk 'platforms\android-35\android.jar'))) { throw 'Android SDK Platform 35 is missing.' }

# This is the exact shared key location and alias used by GPano-Android.
$keyFile = Join-Path $env:USERPROFILE '.gpano\release.keystore'
if (-not (Test-Path $keyFile)) { throw "Existing GPano signing key not found: $keyFile. Run 04a_setup_release_signing.bat first." }
Write-Host ''
Write-Host 'Enter the passwords for your existing personal GPano release key.'
$storeSecure = Read-Host 'Keystore password' -AsSecureString
$keySecure = Read-Host 'Key password (press Enter only if you used the same password)' -AsSecureString
function Convert-SecureToPlain([Security.SecureString]$value) {
    $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($value)
    try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr) }
    finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
}
$env:GPANO_KEYSTORE_FILE = $keyFile
$env:GPANO_KEYSTORE_PASSWORD = Convert-SecureToPlain $storeSecure
$env:GPANO_KEY_ALIAS = 'gpano-release'
$env:GPANO_KEY_PASSWORD = Convert-SecureToPlain $keySecure
if ([string]::IsNullOrWhiteSpace($env:GPANO_KEY_PASSWORD)) { $env:GPANO_KEY_PASSWORD = $env:GPANO_KEYSTORE_PASSWORD }

try {
    if (-not (Test-Path 'local.properties')) { "sdk.dir=$($sdk.Replace('\','/'))" | Set-Content -Encoding ASCII 'local.properties' }
    New-Item -ItemType Directory -Force 'dist' | Out-Null
    $releaseOutput = Join-Path (Get-Location) 'app\build\outputs\apk\release'
    if (Test-Path $releaseOutput) { Get-ChildItem $releaseOutput -Filter '*.apk' -File | Remove-Item -Force }
    Write-Host '[BUILD] Running signed AIO GPano release build...'
    & .\gradlew.bat assembleRelease --no-daemon
    if ($LASTEXITCODE -ne 0) { throw "Gradle release build failed (exit $LASTEXITCODE)." }
    & .\gradlew.bat --stop | Out-Null

    $apk = Join-Path (Get-Location) 'app\build\outputs\apk\release\app-release.apk'
    if (-not (Test-Path $apk)) { throw 'Gradle did not produce app-release.apk.' }
    $buildTools = Get-ChildItem (Join-Path $sdk 'build-tools') -Directory | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    if (-not $buildTools) { throw 'Android SDK Build-Tools were not found.' }
    $apksigner = Join-Path $buildTools.FullName 'apksigner.bat'
    if (-not (Test-Path $apksigner)) { $apksigner = Join-Path $buildTools.FullName 'apksigner' }
    if (-not (Test-Path $apksigner)) { throw 'Android apksigner is missing.' }
    Write-Host '[VERIFY] Verifying APK signature...'
    & $apksigner verify --verbose --print-certs $apk
    if ($LASTEXITCODE -ne 0) { throw 'APK signature verification failed.' }
    $versionName = & (Join-Path $PSScriptRoot 'get_app_version.ps1')
    if ([string]::IsNullOrWhiteSpace($versionName)) { throw 'Could not determine app versionName.' }
    $dest = Join-Path (Get-Location) ("dist\AIO-GPano-$versionName-release.apk")
    Copy-Item -LiteralPath $apk -Destination $dest -Force
    Write-Host "[OK] Signed and verified release APK: $dest"
}
finally {
    Remove-Item Env:\GPANO_KEYSTORE_FILE,Env:\GPANO_KEYSTORE_PASSWORD,Env:\GPANO_KEY_ALIAS,Env:\GPANO_KEY_PASSWORD -ErrorAction SilentlyContinue
    & .\gradlew.bat --stop 2>$null | Out-Null
}
