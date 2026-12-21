# Third-party notices

GPano Windows downloads its processing runtime from DSH-artifacts on first run. The application package itself does not contain Hugin or ExifTool binaries.

The runtime archive contains unmodified upstream distributions pinned by the CI workflow:

- **Hugin 2026.0.0** — installed from the official Windows MSI. Upstream project: <https://hugin.sourceforge.io/>. The extracted distribution retains its upstream license and documentation files.
- **ExifTool 13.69** — the official 64-bit Windows distribution, including `exiftool_files`. Upstream project: <https://exiftool.org/>. The extracted distribution retains its upstream documentation and license files.

When updating either dependency, update `runtime/runtime.json` and `scripts/download_deps.ps1` together, then verify the licenses and notices carried by the downloaded runtime before publishing it.

See [SOURCE_AVAILABILITY.md](SOURCE_AVAILABILITY.md) for the corresponding source locations.
