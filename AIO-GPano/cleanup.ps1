[CmdletBinding(SupportsShouldProcess = $true, ConfirmImpact = 'Medium')]
param(
    [switch]$BuildOutputs,
    [switch]$RuntimeBuilds,
    [switch]$All
)
$ErrorActionPreference = 'Stop'
if (-not ($BuildOutputs -or $RuntimeBuilds -or $All)) {
    throw 'Choose -BuildOutputs, -RuntimeBuilds, or -All. No files were changed.'
}
$root = (Resolve-Path $PSScriptRoot).Path
$targets = [System.Collections.Generic.List[string]]::new()
if ($BuildOutputs -or $All) {
    @(
        '.gradle', 'app/build', 'dist',
        'vendor/oonid-pr/android/proot-engine/build',
        'vendor/oonid-pr/android/proot-engine/.gradle'
    ) | ForEach-Object { $targets.Add($_) }
}
if ($RuntimeBuilds -or $All) {
    @(
        'app/src/main/assets/runtime/rootfs-arm64.tar.gz.bin',
        'app/src/main/assets/runtime/rootfs-arm64.tar.gz.bin.sha256',
        'app/src/main/assets/runtime/rootfs-arm64.tar.gz.bin.manifest',
        'vendor/oonid-pr/android/proot-engine/src/main/jniLibs/arm64-v8a/libproot.so',
        'vendor/oonid-pr/android/proot-engine/src/main/jniLibs/arm64-v8a/libproot-loader.so',
        'vendor/oonid-pr/android/proot-engine/src/main/jniLibs/arm64-v8a/libpr-cli.so',
        'runtime/proot/engine-build-manifest.txt',
        'runtime/proot/engine-build-manifest.txt.sha256',
        'runtime/work'
    ) | ForEach-Object { $targets.Add($_) }
}
$removed = 0
foreach ($relative in ($targets | Select-Object -Unique)) {
    $path = Join-Path $root ($relative -replace '/', [IO.Path]::DirectorySeparatorChar)
    if (Test-Path -LiteralPath $path) {
        if ($PSCmdlet.ShouldProcess($path, 'Remove generated build/runtime artifact')) {
            Remove-Item -LiteralPath $path -Recurse -Force
            $removed++
        }
    }
}
Write-Host "[CLEANUP] Removed $removed generated target(s)."
Write-Host '[PRESERVED] Required upstream Gradle integration module, runtime/proot/engine.lock, Gradle wrapper/distribution, Docker cache, and all source files.'
Write-Host '[NOTE] -RuntimeBuilds forces regeneration of bundled runtime payloads on the next build; -BuildOutputs does not remove them.'
