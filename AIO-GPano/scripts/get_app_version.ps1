$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$gradleConfig = Get-Content (Join-Path $projectRoot 'app\build.gradle.kts') -Raw
if ($gradleConfig -notmatch '(?m)^\s*versionName\s*=\s*"([^"]+)"') {
    throw 'Could not read versionName from app\build.gradle.kts.'
}
Write-Output $Matches[1]
