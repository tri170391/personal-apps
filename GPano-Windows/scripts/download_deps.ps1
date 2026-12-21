$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Root = Split-Path -Parent $PSScriptRoot
$Runtime = Join-Path $Root 'runtime'
$Downloads = Join-Path $Root '.deps-download'
$Temp = Join-Path $Root '.deps-extract'
New-Item -ItemType Directory -Force -Path $Runtime, $Downloads, $Temp | Out-Null

function Get-Download([string]$Url, [string]$Destination, [string]$UserAgent = 'GPano-dependency-setup/1.0') {
    Write-Host "Downloading $Url" -ForegroundColor Cyan
    $curl = Get-Command 'curl.exe' -ErrorAction SilentlyContinue
    if ($curl) {
        & $curl.Source --location --fail --silent --show-error --retry 3 --retry-all-errors --connect-timeout 30 --max-time 1800 --user-agent $UserAgent --output $Destination $Url
        if ($LASTEXITCODE -ne 0) { throw "curl.exe download failed with exit code $LASTEXITCODE" }
    }
    else {
        # Windows PowerShell fallback. curl.exe is included with supported Windows 10/11 releases.
        Invoke-WebRequest -Uri $Url -OutFile $Destination -UseBasicParsing -UserAgent $UserAgent
    }
    if (!(Test-Path $Destination) -or (Get-Item $Destination).Length -lt 1024) {
        throw "Download failed or file is unexpectedly small: $Destination"
    }
}

function Test-MsiHeader([string]$Path) {
    # MSI files use the OLE Compound File signature. This rejects SourceForge
    # error pages, mirror interstitials, and proxy-generated HTML before hashing.
    $stream = [System.IO.File]::OpenRead($Path)
    try {
        $bytes = New-Object byte[] 8
        [void]$stream.Read($bytes, 0, 8)
        $signature = [BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant()
        return ($signature -eq 'd0cf11e0a1b11ae1')
    }
    finally { $stream.Dispose() }
}
function Expand-ZipPayload([string]$Zip, [string]$Destination) {
    if (Test-Path $Destination) { Remove-Item $Destination -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    Expand-Archive -LiteralPath $Zip -DestinationPath $Destination -Force
}

try {
    # Reuse a previously staged Hugin runtime. This makes retries after an
    # ExifTool failure fast and avoids needless SourceForge mirror hops.
    $huginTarget = Join-Path $Runtime 'hugin'
    $stagedHuginExe = Join-Path $huginTarget 'bin\hugin_executor.exe'
    $expectedHuginHash = '045e304ad231cd6db6836f4395940ca65ab67f0d5d9d6bbee936ff0782a611f6'
    $huginHash = $null
    if (Test-Path $stagedHuginExe) {
        Write-Host "Using already staged Hugin: $stagedHuginExe" -ForegroundColor Green
        $huginHash = 'reused-existing-staged-runtime'
    }
    else {
        # Use SourceForge's canonical file-download endpoint. The direct mirror
        # hostnames previously hardcoded here returned 404 or failed DNS; the
        # canonical endpoint selects an available mirror automatically.
        $huginMsi = Join-Path $Downloads 'Hugin-2026.0.0-win64.msi'
        $huginUrl = 'https://sourceforge.net/projects/hugin/files/hugin/hugin-2026.0/Hugin-2026.0.0-win64.msi/download'
        if (Test-Path $huginMsi) { Remove-Item -LiteralPath $huginMsi -Force }
        Get-Download $huginUrl $huginMsi
        if (!(Test-MsiHeader $huginMsi)) { throw 'SourceForge did not return an MSI payload for Hugin. The downloaded response is not a valid MSI; refusing to stage it.' }
        $candidateHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $huginMsi).Hash.ToLowerInvariant()
        if ($candidateHash -ne $expectedHuginHash) { throw "Hugin MSI SHA-256 mismatch. Expected $expectedHuginHash; got $candidateHash. Refusing to stage an unverified installer." }
        $huginHash = $candidateHash

        $huginExtract = Join-Path $Temp 'hugin'
        if (Test-Path $huginExtract) { Remove-Item $huginExtract -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $huginExtract | Out-Null
        Write-Host 'Extracting Hugin MSI without installing it...' -ForegroundColor Cyan
        $msiArgs = "/a `"$huginMsi`" /qn TARGETDIR=`"$huginExtract`""
        $proc = Start-Process -FilePath 'msiexec.exe' -ArgumentList $msiArgs -Wait -PassThru
        if ($proc.ExitCode -ne 0) { throw "Hugin MSI administrative extraction failed: $($proc.ExitCode)" }
        $huginExe = Get-ChildItem -Path $huginExtract -Filter 'hugin_executor.exe' -Recurse -File | Select-Object -First 1
        if (!$huginExe) { throw 'The downloaded Hugin MSI did not contain hugin_executor.exe.' }
        $huginBin = $huginExe.Directory.FullName
        if ((Split-Path -Leaf $huginBin) -ne 'bin') { throw 'Unexpected Hugin MSI layout: executor is not under a bin directory.' }
        $huginInstallRoot = Split-Path -Parent $huginBin
        if (Test-Path $huginTarget) { Remove-Item $huginTarget -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $huginTarget | Out-Null
        Get-ChildItem -Path $huginInstallRoot -Force | Copy-Item -Destination $huginTarget -Recurse -Force
        $system64 = Join-Path $huginExtract 'System64'
        if (Test-Path $system64) { Copy-Item $system64 (Join-Path $huginTarget 'System64') -Recurse -Force }
        if (!(Test-Path $stagedHuginExe)) { throw 'Hugin staging completed but hugin_executor.exe is missing.' }
        Write-Host "Hugin staged: $stagedHuginExe" -ForegroundColor Green
    }

    # Fixed, known official ExifTool release. Do not auto-discover latest.
    $exifVersion = '13.59'
    $exifFileName = "exiftool-${exifVersion}_64.zip"
    $exifUrl = "https://sourceforge.net/projects/exiftool/files/$exifFileName/download"
    $expectedExifHash = '44b512b25af500724ba579d0a53c8fc5851628b692dd5e5d94ae4a15c2cba9ec'
    $exifTarget = Join-Path $Runtime 'exiftool'
    $stagedExif = Join-Path $exifTarget 'exiftool.exe'
    $actualExifHash = $null
    $reuseExif = $false
    if (Test-Path $stagedExif) {
        try {
            $stagedVersion = (& $stagedExif -ver | Select-Object -First 1).Trim()
            if ($stagedVersion -eq $exifVersion) {
                $reuseExif = $true
                $actualExifHash = 'reused-existing-staged-runtime'
                Write-Host "Using already staged ExifTool: $stagedExif" -ForegroundColor Green
            }
        }
        catch { }
    }
    if (!$reuseExif) {
        $exifZip = Join-Path $Downloads $exifFileName
        Write-Host "Using pinned ExifTool release: $exifVersion" -ForegroundColor Green
        if (Test-Path $exifZip) { Remove-Item -LiteralPath $exifZip -Force }
        Get-Download $exifUrl $exifZip 'Wget'
        $actualExifHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $exifZip).Hash.ToLowerInvariant()
        if ($actualExifHash -ne $expectedExifHash) { throw "ExifTool ZIP SHA-256 mismatch. Expected $expectedExifHash; got $actualExifHash. Refusing to stage an unverified archive." }
        $exifExtract = Join-Path $Temp 'exiftool'
        Expand-ZipPayload $exifZip $exifExtract
        $exifExe = Get-ChildItem -Path $exifExtract -Filter 'exiftool(-k).exe' -Recurse -File | Select-Object -First 1
        if (!$exifExe) { $exifExe = Get-ChildItem -Path $exifExtract -Filter 'exiftool.exe' -Recurse -File | Select-Object -First 1 }
        if (!$exifExe) { throw 'ExifTool archive did not contain its Windows executable.' }
        if (Test-Path $exifTarget) { Remove-Item $exifTarget -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $exifTarget | Out-Null
        $exifDir = $exifExe.Directory.FullName
        Get-ChildItem -Path $exifDir -Force | Copy-Item -Destination $exifTarget -Recurse -Force
        $kExe = Join-Path $exifTarget 'exiftool(-k).exe'
        if (!(Test-Path $stagedExif) -and (Test-Path $kExe)) { Copy-Item $kExe $stagedExif }
        if (!(Test-Path $stagedExif)) { throw 'Failed to stage exiftool.exe.' }
        $actualExifVersion = (& $stagedExif -ver | Select-Object -First 1).Trim()
        if ($actualExifVersion -ne $exifVersion) { throw "ExifTool version mismatch. Expected $exifVersion; got $actualExifVersion." }
        Write-Host "ExifTool $actualExifVersion staged." -ForegroundColor Green
    }

    # Runtime manifest for reproducibility and troubleshooting.
    $manifest = [ordered]@{
        generatedUtc = (Get-Date).ToUniversalTime().ToString('o')
        hugin = '2026.0.0'
        huginMsiSha256 = $huginHash
        exiftool = $exifVersion
        exiftoolZipSha256 = $actualExifHash
    }
    $manifest | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $Runtime 'runtime-manifest.json') -Encoding UTF8

    Write-Host ''
    Write-Host 'Hugin and ExifTool are staged for runtime packaging.' -ForegroundColor Green
}
finally {
    if (Test-Path $Temp) { Remove-Item $Temp -Recurse -Force -ErrorAction SilentlyContinue }
}
