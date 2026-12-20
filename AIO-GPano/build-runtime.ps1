param(
    [string]$WslDistro = '',
    [switch]$RootfsOnly,
    [switch]$EngineOnly,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'
if ($RootfsOnly -and $EngineOnly) { throw 'Choose either -RootfsOnly or -EngineOnly, not both.' }
. (Join-Path $PSScriptRoot 'wsl-common.ps1')
$WslDistro = Resolve-WslDistro $WslDistro
Write-Host "[WSL] Using distribution: $WslDistro"
$project = (Resolve-Path -LiteralPath $PSScriptRoot).Path
# WSL's command-line argument handling can consume Windows backslashes when a
# path is passed directly (for example C:\Users\name becomes C:Username).
# wslpath accepts the equivalent forward-slash Windows form, which is safe to
# pass through wsl.exe and still handles spaces in the path.
$projectForWsl = $project -replace '\\', '/'
$wslPathOutput = & wsl.exe -d $WslDistro -- wslpath -a $projectForWsl 2>&1
$wslPathExitCode = $LASTEXITCODE
if ($wslPathExitCode -ne 0) {
    throw "Could not resolve project path in WSL distribution '$WslDistro'. wslpath returned exit code $wslPathExitCode. Output: $wslPathOutput"
}
$wslPath = ($wslPathOutput | Out-String).Trim()
if ([string]::IsNullOrWhiteSpace($wslPath)) {
    throw "wslpath returned an empty project path for distribution '$WslDistro'."
}
$forceArg = @()
if ($Force) { $forceArg = @('--force') }

    if (-not $EngineOnly) {
        Write-Host '[RUNTIME] Checking/building fixed Debian ARM64 rootfs…'
        & wsl.exe -d $WslDistro -- bash "$wslPath/runtime/rootfs/build-rootfs.sh" @forceArg
        if ($LASTEXITCODE -ne 0) { throw 'Debian rootfs build failed.' }
    }
    if (-not $RootfsOnly) {
        Write-Host '[RUNTIME] Checking/building upstream Android PRoot engine…'
        & wsl.exe -d $WslDistro -- bash "$wslPath/runtime/proot/build-proot-engine.sh" @forceArg
        if ($LASTEXITCODE -ne 0) { throw 'Android PRoot engine build failed.' }
    }
Write-Host '[OK] Runtime preparation complete. Valid prebuilt artifacts were reused.'
