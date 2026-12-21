# GPano Windows

**Version:** 1.2.2 — see [`CHANGELOG.md`](CHANGELOG.md) for release history. The authoritative version is maintained in `Directory.Build.props`.

GPano Windows is a standalone Windows desktop frontend for the single-photo Hugin GPano remapping workflow. It uses the full `hugin_executor` pipeline, produces the final JPEG directly from Hugin, and does not invoke WSL, Bash or a terminal UI. CPU-only processing; GPU acceleration is not used.

This project is separate from the GPano Android application. It has its own Windows version, workflow, release artifact and processing runtime; it does not use GPano-Android's Debian/PRoot rootfs.

## Current functionality

- Add multiple TIFFs, add a folder, or drag files/folders onto the window.
- Process each TIFF independently using one copy of the single-image PTO template per job.
- Bounded worker pool, separate Hugin threads-per-job setting and memory guard.
- Cancel active Hugin process trees.
- Discover Hugin output by prefix and extension.
- Configure Hugin to emit JPEG directly at quality 90, following the proven reference PTO directives.
- Validate GPano XMP metadata with ExifTool without rewriting or copying metadata.
- Reject output when a required GPano field is missing or its value is invalid.
- Retain failed work directories and diagnostics under `<output>\_failed`.
- Output previews, queue progress and ETA.

## First-run runtime

The application package contains only a small `runtime/runtime.json` manifest. The complete Hugin and ExifTool runtime is published separately by GitHub Actions to the public DSH-artifacts Google Drive folder.

On first launch, or when the manifest SHA-256 changes, GPano Windows:

1. Downloads the runtime ZIP over HTTPS.
2. Verifies its byte size and SHA-256.
3. Extracts it into application-folder staging.
4. Checks for `hugin/bin/hugin_executor.exe`, `exiftool/exiftool.exe` and `exiftool/exiftool_files`.
5. Activates it atomically and deletes the downloaded archive.

The installed runtime is stored at `<GPano folder>\runtime\active`. Subsequent launches reuse it without downloading again, and updating the application in place reuses it when the manifest SHA-256 still matches. Because the runtime and settings live beside `GPano.exe`, the whole application folder can be moved or copied to another location and remains usable offline.

If the application folder is not writable, GPano Windows offers to restart itself through UAC with administrator rights so the portable runtime and settings can still be written beside the executable. If elevation is declined or the folder is still not writable, the app exits rather than silently falling back to per-user storage.

The runtime archive layout is:

```text
hugin/
  bin/hugin_executor.exe
  ... complete Hugin Windows installation
exiftool/
  exiftool.exe
  exiftool_files/
```

`runtime/runtime.json` in the repository is a placeholder. The release workflow replaces its file ID, SHA-256 and size in the built app package. A locally built app with the placeholder manifest cannot download a runtime. Dependency versions are pinned to Hugin 2026.0.0 and ExifTool 13.69.

## GitHub Actions

[`.github/workflows/gpano-windows.yml`](https://github.com/tri170391/personal-apps/blob/main/.github/workflows/gpano-windows.yml) builds this project on `windows-latest` and publishes on `ubuntu-24.04`.

The workflow runs on pushes that touch `GPano-Windows/**` or the workflow itself, and on manual dispatch. It has four stages:

- **Runtime build:** stages the pinned Hugin and ExifTool trees, then creates a deterministic runtime ZIP.
- **Runtime publish:** verifies the archive and publishes it to `GPano-Windows/runtime/` in DSH-artifacts.
- **App build:** publishes the self-contained Windows x64 application with .NET 8.
- **Release:** injects the published runtime manifest into the app package, creates `GPano-Windows-x64-v<version>.zip` with the same versioned top-level folder, and uploads it as an Actions artifact and to DSH-artifacts.

No source ZIPs are produced. The source lives in this repository. The former BAT build/package/dependency scripts have been removed; local packaging is not a supported entry point.

## Local development

Windows 10/11 x64 and the .NET 8 SDK are required.

```powershell
dotnet publish .\src\GpanoApp\GpanoApp.csproj -c Release -r win-x64 `
  --self-contained true -p:PublishSingleFile=true `
  -p:IncludeNativeLibrariesForSelfExtract=true -o .\dist\win-x64
```

A local publish contains the placeholder runtime manifest unless you replace `runtime\runtime.json` with a real published manifest. The supported release path is GitHub Actions.

## Configuration and settings

The packaged defaults live in `config/`:

- `config/template.pto` — the single-image Hugin template. It is read in place beside the application at `config\template.pto`, keeping the template portable with the application folder.
- `config/gpano.ini` — plain-text INI configuration containing the output directory and parallelism settings. It is read and written in place beside the application.

The Settings page is accessible only from the job-preparation screen. It edits the parallelism values and writes them to `gpano.ini`. Saving updates only the managed keys, preserving comments, section order and user-added settings. The output directory is also persisted in that configuration file. Each batch reads the portable template copy. Back up the `config` folder to preserve settings and template customisations.

Default parallelism is 2 workers and 12 Hugin threads per job. Valid ranges are 1–8 workers and 1–64 threads per job. Runtime paths are app-managed and are not user settings. Hugin is configured per job to emit JPEG directly; unexpected TIFF output is treated as a failed job rather than silently converted.

## Processing semantics

For each source file, GPano creates an isolated scratch folder under `%TEMP%\GPano`, copies the template, rewrites its single image filename and hard-links the source TIFF (falling back to a copy). It invokes:

```text
hugin_executor.exe -s -t THREADS -p OUTPUT_PREFIX job.pto
```

Hugin is instructed through PTO directives to emit JPEG at quality 90. ExifTool reads the seven required GPano XMP fields; GPano checks projection type, numeric values and cropped-area bounds, and does not modify image metadata. The validated JPEG is moved into the selected output folder as `<source-basename>.jpg`. Existing outputs are skipped. Failed jobs are retained under `_failed`; failed images are never published.

For one-image remap jobs, Hugin may create a numbered TIFF output and then return a non-zero status because Enblend has only one input to blend. GPano accepts that specific case only when the log contains Enblend's single-input notice and exactly one non-empty image output was produced. Other non-zero Hugin results remain failures.

## Two-state workflow

The application has a preparation screen and a progress screen after the one-time runtime check. Settings can only be opened from preparation. Selecting TIFFs or a folder starts the batch and replaces preparation with progress. When the batch completes or is stopped, the progress screen becomes a finished screen with only a Close action; start another batch by closing and relaunching GPano Windows.

## Upstream binary sources

- Hugin Windows downloads: <https://hugin.sourceforge.io/download/>
- ExifTool Windows executable and `exiftool_files`: <https://exiftool.org/install.html>

The CI runtime builder uses SourceForge's canonical download endpoints, verifies the pinned Hugin MSI SHA-256, verifies the pinned ExifTool archive SHA-256, and checks the extracted tool versions. It reuses already staged versions when their versions match. Updating either dependency requires updating `runtime/runtime.json` and the pinned downloader together, then testing the full workflow.

## Verification status

GitHub Actions verifies the Windows build and packaging. The user reported that the v1.2.2 portable runtime and UAC workflows work in Windows tests. A complete written acceptance record, including real TIFF processing and throughput results, is still required. See [`docs/TEST_PLAN.md`](docs/TEST_PLAN.md).
