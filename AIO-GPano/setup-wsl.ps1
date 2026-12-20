[CmdletBinding()]
param([string]$WslDistro = '')
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'wsl-common.ps1')
try {
    $resolvedDistro = Resolve-WslDistro $WslDistro
    Write-Host "[WSL] Using distribution: $resolvedDistro"
    $scriptPath = (Join-Path $PSScriptRoot 'runtime/proot/setup-wsl.sh') -replace '\\', '/'
    $projectPath = (Resolve-Path $PSScriptRoot).Path -replace '\\', '/'
    $wslScript = (& wsl.exe -d $resolvedDistro -- wslpath -a "$projectPath/runtime/proot/setup-wsl.sh" 2>&1 | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($wslScript)) { throw "Could not resolve setup script path in WSL: $wslScript" }
    & wsl.exe -d $resolvedDistro -- bash $wslScript
    if ($LASTEXITCODE -ne 0) { throw "WSL prerequisite setup failed in '$resolvedDistro' with exit code $LASTEXITCODE." }
    Write-Host '[OK] WSL build prerequisites are ready.'
} catch {
    Write-Host "[ERROR] $($_.Exception.Message)" -ForegroundColor Red
    exit 1
}
