function Get-AvailableWslDistros {
    $raw = & wsl.exe --list --quiet 2>&1
    $exitCode = $LASTEXITCODE
    if ($exitCode -ne 0) {
        throw "Could not list WSL distributions (exit code $exitCode). Run 'wsl --list --verbose' in PowerShell to inspect your WSL installation. Output: $raw"
    }
    $names = @($raw | ForEach-Object { (($_ -replace "`0", '') -replace "`r", '').Trim() } | Where-Object { $_ -and $_ -notmatch '^Windows Subsystem' } | Select-Object -Unique)
    return $names
}

function Resolve-WslDistro([string]$Requested) {
    $available = @(Get-AvailableWslDistros)
    if ($available.Count -eq 0) {
        throw "No WSL distributions are installed. Install Ubuntu from the Microsoft Store or run 'wsl --install -d Ubuntu', then reopen this project."
    }
    if (-not [string]::IsNullOrWhiteSpace($Requested)) {
        if ($available -contains $Requested) { return $Requested }
        throw "WSL distribution '$Requested' is not installed. Available distributions: $($available -join ', '). Run with -WslDistro '<exact name>' or install the intended distribution."
    }
    $ubuntu = @($available | Where-Object { $_ -match '^Ubuntu($|[- ])' })
    if ($ubuntu.Count -eq 1) { return $ubuntu[0] }
    if ($ubuntu.Count -gt 1) {
        throw "Multiple Ubuntu distributions are installed: $($ubuntu -join ', '). Specify one with -WslDistro '<exact name>'."
    }
    if ($available.Count -eq 1) { return $available[0] }
    throw "No unambiguous Ubuntu distribution found. Available distributions: $($available -join ', '). Specify one with -WslDistro '<exact name>'."
}
