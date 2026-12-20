$ErrorActionPreference = 'Stop'
$keyDir = Join-Path $env:USERPROFILE '.gpano'
$keyFile = Join-Path $keyDir 'release.keystore'
$alias = 'gpano-release'

if (Test-Path $keyFile) {
    Write-Host "[INFO] Existing shared GPano keystore found: $keyFile"
    Write-Host "[INFO] Alias expected by AIO GPano: $alias"
    Write-Host '[INFO] The existing key will not be overwritten.'
    exit 0
}

$keytool = Get-Command keytool.exe -ErrorAction SilentlyContinue
if (-not $keytool) { $keytool = Get-Command keytool -ErrorAction SilentlyContinue }
if (-not $keytool) { throw 'JDK keytool was not found. Install/configure JDK 17 first.' }
New-Item -ItemType Directory -Path $keyDir -Force | Out-Null
Write-Host ''
Write-Host 'Create the permanent GPano signing key shared with the other GPano app.'
Write-Host "Keystore: $keyFile"
Write-Host "Alias:    $alias"
Write-Host 'If the other app already created this key, this step will simply reuse it.'
Write-Host 'Do not lose the keystore or its passwords; Android requires the same signing identity for updates.'
& $keytool.Source -genkeypair -v -keystore $keyFile -alias $alias -keyalg RSA -keysize 4096 -validity 10000 -dname 'CN=GPano Personal App'
if ($LASTEXITCODE -ne 0) {
    if (Test-Path $keyFile) { Remove-Item -LiteralPath $keyFile -Force }
    throw 'keytool could not create the keystore.'
}
Write-Host '[OK] Shared GPano keystore created. Back it up securely.'
