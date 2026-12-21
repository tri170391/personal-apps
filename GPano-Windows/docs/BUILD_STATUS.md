# Build and verification status

## Implemented in source

- WPF Windows x64 application shell.
- TIFF file/folder selection and drag/drop.
- Output folder setting and persistent local settings.
- Two latest JPEG output previews.
- Independent per-photo scratch folders and PTO rewrite.
- Hard-link staging with copy fallback.
- Full `hugin_executor -s -t N -p PREFIX job.pto` process invocation.
- Bounded parallel workers, processor-count thread clamp, conservative available-RAM launch guard.
- Process-tree cancellation.
- Direct JPEG output from Hugin at quality 90; read-only GPano metadata verification.
- Required GPano tag validation for projection type, numeric values and cropped-area bounds.
- TIFF-to-JPEG conversion, XMP copying and libvips removed from the pipeline and required runtime.
- Failed scratch retention and error log.
- Self-contained .NET publish through the GitHub Actions Windows workflow.
- Separate versioned runtime publication and first-run runtime download, verification, extraction and activation.
- UAC-elevated restart fallback when the portable application folder is not writable.
- Source package contains no bundled Hugin or ExifTool binaries.

## CI

The workflow is `.github/workflows/gpano-windows.yml`. It builds the runtime and app on `windows-latest`, publishes the runtime and release package through DSH-artifacts, and uploads the versioned application ZIP as an Actions artifact.

The former BAT build, packaging and dependency scripts are removed. Source ZIPs are no longer produced.

## Verification still required

The CI build verifies compilation and packaging. The user reported that the v1.2.2 portable runtime and UAC workflows work in Windows tests. A complete written acceptance record with representative TIFF files is still required:

- Confirm the first-run runtime download, SHA-256 verification, extraction and reuse.
- Confirm Hugin emits JPEG directly and ExifTool validates the seven GPano fields.
- Confirm the output is visually correct.
- Confirm failure retention, cancellation and throughput against the reference workflow.

Complete `docs/TEST_PLAN.md` before treating a release as production-ready.
