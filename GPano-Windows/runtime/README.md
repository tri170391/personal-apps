# Downloaded Windows runtime

The runtime is not bundled in the app. GitHub Actions stages the complete Hugin
and ExifTool x64 trees, publishes one versioned runtime ZIP to DSH-artifacts and
injects its Drive file ID, SHA-256 and size into `runtime.json` in the release
package.

The runtime archive layout is:

- `hugin/` — complete Hugin Windows installation, including `bin/hugin_executor.exe`.
- `exiftool/` — ExifTool executable and `exiftool_files/`, including `exiftool.exe`.

On first launch, GPano Windows downloads the archive into the application's
`runtime` folder, verifies its size and SHA-256, extracts it into staging,
validates both tools, activates it atomically under `runtime/active` and deletes
the archive. Later launches reuse the installed runtime when the manifest
SHA-256 matches. Processing is offline after installation. The runtime stays
with the application folder, so the portable folder can be moved or copied.
If the folder is not writable, the app offers a UAC-elevated restart instead of
falling back to per-user storage.

`runtime.json` is the source-side placeholder. The release workflow replaces
the file ID and checksum in the built app package. A locally built app with the
placeholder manifest cannot download a runtime.

The dependency versions are pinned to Hugin 2026.0.0 and ExifTool 13.69. Update
them deliberately as a tested set in both `runtime.json` and
`scripts/download_deps.ps1`; do not switch to moving latest URLs.
