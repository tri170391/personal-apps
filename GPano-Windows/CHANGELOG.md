# Changelog

## [1.2.2] - 2026-12-21

### Added
- UAC elevation prompt when the portable application folder is not writable, restarting GPano Windows with administrator rights so the runtime and portable settings can be stored beside the executable.
- Clean exit when elevation is declined or the folder remains unwritable; no fallback to per-user storage.

## [1.2.1] - 2026-12-21

### Fixed
- Store the downloaded runtime under `<GPano folder>\runtime\active` instead of `%LOCALAPPDATA%`, keeping the application folder portable.
- Report a clear error when the application folder is not writable for runtime installation.

### Changed
- Documentation and acceptance checks now describe the portable runtime location and verify that a copied application folder works offline.
- Existing 1.2.0 per-user runtimes under `%LOCALAPPDATA%` are not migrated; 1.2.1 downloads the runtime into the application folder on first launch.

## [1.2.0] - 2026-12-21

### Added
- Separate GPano Windows GitHub Actions workflow that builds the runtime and application, publishes both to DSH-artifacts, and uploads the versioned application ZIP as an Actions artifact.
- First-run runtime download with manifest file ID, byte size and SHA-256 verification, safe extraction, tool validation and atomic activation.
- Runtime installation beside the application, reused across GPano Windows app versions when the manifest checksum matches.
- Startup runtime preparation window with download progress, retry and failure details.

### Changed
- The app package no longer bundles Hugin or ExifTool; it contains only `runtime/runtime.json` pointing to the published runtime archive.
- Runtime and application artifacts are separate from GPano Android, with distinct workflow, Drive paths, versions and runtime layout.
- Source is maintained in the GitHub repository. Source ZIPs are no longer produced.
- Documentation now describes the CI release path and first-run runtime setup.
- ExifTool runtime pin updated to 13.69 after the previously pinned 13.59 Windows ZIP was removed from SourceForge.

### Removed
- `build_windows.bat`, `package_zip.bat`, `setup_deps.bat` and the local publish/package/stage PowerShell helpers.
- Bundled runtime staging in the application package.
- The unused PATH/registry tool locator.

## [1.1.1] - 2026-12-21

### Fixed
- Preserve existing INI comments, section order and user-added settings when the Settings page saves `config/gpano.ini`.
- Validate GPano `ProjectionType` and numeric pixel fields, including cropped-area bounds, instead of accepting any non-empty value.
- Correct the ExifTool metadata diagnostic invocation to inspect the final JPEG once.

### Changed
- Updated build and verification documentation to match the direct-JPEG pipeline and current UI.

## [1.1.0] - 2026-11-28

### Changed
- Configure each generated PTO with `#hugin_outputImageType jpg` and `#hugin_outputJPEGQuality 90`, matching the established reference workflow.
- Treat Hugin-produced JPEG as the final image; use ExifTool read-only to verify the seven required GPano fields.
- Remove TIFF-to-JPEG conversion and metadata-copying from the processing pipeline. Unexpected TIFF output now fails safely rather than invoking a fallback converter.
- Remove libvips from the required Windows runtime and dependency-download workflow.


## [1.0.3] - 2026-11-27

### Changed
- Keep the source-project ZIP filename versioned while restoring the stable `GPano-Windows/` top-level folder name. The distributable ZIP and its inner folder remain versioned.


## [1.0.2] - 2026-11-27

### Changed
- Version the source-project ZIP filename while keeping its top-level extracted folder stable as `GPano-Windows/`.
- Keep the distributable ZIP and its top-level folder versioned as `GPano-Windows-x64-v<version>/`.


All notable GPano changes are recorded here. The historical entries below are a
retrospective reconstruction from the project iterations and delivered archives;
they are milestone labels, not claims that immutable release tags existed at the time.

## [1.0.1] - 2026-11-27

### Added
- Establish a consistent Semantic Versioning system (`MAJOR.MINOR.PATCH`).
- Add `Directory.Build.props` as the single source of truth for application version
  metadata; assembly, file and informational versions derive from it.
- Include `VERSION.txt` in published output and version the distributable ZIP filename.

### Fixed
- Package the published `dist\win-x64` application rather than the source tree.
- Keep ZIP creation separate from the normal build/publish operation.

## [1.0.0] - 2026-11-27

### Fixed
- Remove unused WPF image-resource declarations that were associated with the
  startup-time XAML image decoder exception. Retain the executable icon through
  the MSBuild `ApplicationIcon` property. The user confirmed this build starts.

### Included baseline
- Windows WPF application with batch TIFF queue, parallel Hugin jobs, progress,
  ETA, cancellation, output previews and finished-state workflow.
- Portable INI settings and PTO template.
- Bundled-runtime staging for Hugin, ExifTool and libvips, with pinned dependency
  setup and runtime manifest generation.
- GPano metadata validation and failed-job diagnostics.
- Separate build/publish and optional packaging scripts.

## Retrospective development milestones (pre-1.0)

These labels group earlier work into coherent feature milestones. They are provided
for traceability and should not be interpreted as published release artifacts.

- **0.1.0 — Initial Windows application:** first functional native WPF application
  and Hugin-backed batch workflow.
- **0.2.0 — UI workflow:** dark UI, preparation/processing/finished states, compact
  controls, preview layout and window polish.
- **0.3.0 — Processing feedback:** queue progress, per-file subprogress, Hugin
  activity reporting, spinner and ETA improvements.
- **0.4.0 — Portable configuration:** INI settings, editable parallelism and
  app-relative PTO/config handling.
- **0.5.0 — Runtime bundling:** dependency staging and removal of WinGet-dependent
  runtime setup.
- **0.6.0 — Pinned dependencies:** fixed Hugin, ExifTool and libvips versions,
  download validation and runtime manifest.
- **0.7.0 — Processing hardening:** output discovery, TIFF conversion, GPano field
  validation, failure retention and single-image Hugin handling.
- **0.8.0 — Preview and interaction refinements:** preview filename handling, black
  preview backgrounds, single-instance behavior and UI fixes.
- **0.9.0 — Release preparation:** self-contained Windows publish, executable icon,
  portable runtime layout and build/package separation.

## Versioning policy

- **PATCH** (`1.0.x`): backward-compatible fixes, packaging corrections and small
  maintenance changes.
- **MINOR** (`1.x.0`): backward-compatible user-facing features or significant
  capability additions.
- **MAJOR** (`x.0.0`): incompatible changes to configuration, workflow or supported
  interfaces.
- Pre-release versions use SemVer suffixes such as `1.1.0-beta.1`.
- Update the version in `Directory.Build.props` for each release. Do not independently
  edit the project file's version or hard-code versions in packaging scripts.
- Add a `CHANGELOG.md` entry in the same change. Keep release ZIPs versioned and
  preserve prior release archives rather than silently overwriting them.
