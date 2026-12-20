[CmdletBinding()]
param([string]$Output = '')
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path $PSScriptRoot).Path
$parent = Split-Path $root -Parent
if ([string]::IsNullOrWhiteSpace($Output)) {
    $gradle = Get-Content -LiteralPath (Join-Path $root 'app/build.gradle.kts') -Raw
    if ($gradle -notmatch 'versionName\s*=\s*"([^"]+)"') { throw 'Could not read versionName from app/build.gradle.kts.' }
    $version = $Matches[1]
    $Output = "AIO-GPano-v$version-source.zip"
}
$outPath = if ([IO.Path]::IsPathRooted($Output)) { $Output } else { Join-Path $parent $Output }
if (Test-Path -LiteralPath $outPath) { Remove-Item -LiteralPath $outPath -Force }
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$stream = [IO.File]::Open($outPath, [IO.FileMode]::CreateNew)
try {
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create)
    try {
        $prefix = 'AIO-GPano/'
        $skipDirs = @('.git', '.gradle', '.build', '.idea', '__pycache__', 'build', 'dist', 'work')
        $skipFiles = @('local.properties', 'keystore.properties', 'release-keystore.jks')
        Get-ChildItem -LiteralPath $root -Force -Recurse | ForEach-Object {
            $relative = [IO.Path]::GetRelativePath($root, $_.FullName).Replace('\','/')
            $parts = $relative.Split('/')
            if ($parts | Where-Object { $skipDirs -contains $_ }) { return }
            if (-not $_.PSIsContainer -and $skipFiles -contains $_.Name) { return }
            $entryName = $prefix + $relative + $(if ($_.PSIsContainer) { '/' } else { '' })
            if ($_.PSIsContainer) { [void]$zip.CreateEntry($entryName) }
            else { [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $_.FullName, $entryName, [IO.Compression.CompressionLevel]::Optimal) }
        }
    } finally { $zip.Dispose() }
} finally { $stream.Dispose() }
Write-Host "[OK] Source archive: $outPath"
Write-Host '[INFO] The archive keeps the AIO-GPano root folder and includes any already-built runtime payloads and upstream library source.'
