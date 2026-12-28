# GPano Android status

## Project identity

- App label: **GPano Android**
- Android application ID: **`com.aio.gpano`**
- Target ABI: **`arm64-v8a`**
- Independent project; existing GPano v1.1.29 is not modified.

## Runtime architecture

- Fixed Debian Trixie ARM64 rootfs, built by the reusable `gpano-rootfs` GitHub Actions workflow.
- Existing Android-native PRoot engine from `oonid/pr`, built by the reusable `gpano-proot-engine` workflow at the commit pinned in `runtime/proot/engine.lock`.
- Upstream `ProotHost` / `ProotLauncher` APIs and native PTY bridge.
- No Termux app, RUN_COMMAND service or package installation.
- The rootfs is downloaded from the public DSH-artifacts Google Drive file named by the APK runtime manifest, SHA-256 verified, and extracted into the `pr-cli` installed-rootfs layout. The downloaded archive is deleted after installation.
- The app runs a smoke test through `pr-cli login aio-gpano`.

## Implemented in source

- Android application identity and Compose panorama-processing UI ported from the original GPano Android 1.1.29.
- Batch TIFF selection, preparation, worker/thread controls, progress/ETA, activity logs, dual previews, cancellation, and non-empty final JPEG checks.
- Runtime adapter replacing Termux RUN_COMMAND with the Debian/PRoot command session.
- Shared-storage input access through the engine's `/storage` bind; app-private output staging followed by SAF/MediaStore publication.
- First-use runtime download, SHA-256 verification, extraction, atomic activation and installed-runtime version tracking.
- Integration of the upstream `:proot-engine` Gradle module from the pinned engine build.
- Runtime launcher using `ProotHost` and `ProotLauncher`, not direct ProcessBuilder execution of PRoot.
- Source commit lock and SHA-256 build manifest generation.
- Android build-time temporary paths and cancellation cleanup using `files/temp`.
- Landscape orientation uses sensor-driven normal/reverse landscape rotation (180°), with orientation/screen-size configuration changes handled without Activity recreation.

## Build and CI

- `.github/workflows/gpano-android.yml` orchestrates app builds. It checks the Actions caches before calling runtime builders.
- `.github/workflows/gpano-rootfs.yml` builds the rootfs only when its cache key is missing or when manually dispatched.
- `.github/workflows/gpano-proot-engine.yml` builds the engine only when its cache key is missing or when manually dispatched; it is reusable by other repositories.
- The release workflow requires the GPano signing secrets, builds a signed release APK, verifies it with `apksigner` and uploads only that APK.
- Debug, unsigned release and source ZIP artifacts are no longer produced or delivered.

GitHub Actions has built the Debian rootfs, the pinned PRoot engine and the signed release APK successfully. The release APK is verified with `apksigner` before upload. The user confirmed that v0.2.18 was installed and worked successfully on the Lenovo Legion Y700, including the runtime-download and processing path.

## Device verification

- User-confirmed: v0.2.18 installs, downloads/extracts the runtime and processes panoramas successfully on the Lenovo Legion Y700.
- CI-verified: v0.2.19 rename build and v0.2.20 rotation build; v0.2.20 device testing of the 180-degree rotation is still pending.
- Dedicated edge-case verification still to be recorded for multi-image batches, cancellation, force-stop recovery, SAF/MediaStore publication, and the intermittent metadata-stage failure.

## Acceptance criteria

1. GitHub Actions builds the rootfs and the pinned engine, and the APK workflow succeeds.
2. The signed release APK installs beside the existing GPano app.
3. First-launch runtime download, SHA-256 verification and rootfs extraction succeed.
4. The Debian/Hugin smoke test runs through `ProotLauncher`.
5. A single original TIFF is processed with standard `hugin_executor -s -t THREADS -p PREFIX JOB_PTO`; PTO output directives remain `#hugin_outputImageType jpg` and `#hugin_outputJPEGQuality 90`.
6. The final JPEG is published to the selected destination with embedded GPano metadata and no separate metadata-writing stage.
7. Batch progress, cancellation, failure handling and temporary-file cleanup remain correct on repeated runs.

## Runtime cache policy

- Rootfs cache key covers `runtime/rootfs/Dockerfile`, `template.pto`, `smoke-test.sh` and `build-rootfs.sh`.
- Engine cache key covers `runtime/proot/engine.lock`, `build-proot-engine.sh` and `patch-upstream-engine.py`.
- An app-only change reuses both caches; it does not rebuild either runtime component.
- A runtime component is rebuilt only when its own inputs change, its cache is unavailable, or its builder workflow is dispatched manually.
- Docker and Gradle caches are managed by GitHub Actions; no local build-script cleanup is required.

## Historical notes

- v0.2.12 introduced one PRoot session per batch.
- v0.2.13 added live per-job progress.
- v0.2.14 introduced the centralised `files/temp` workspace.
- v0.2.15 corrected temporary-path handling for debug builds and made cancellation wait for job process groups before cleanup.
- The legacy Windows/WSL batch and PowerShell build scripts were removed in the GitHub Actions migration.
- v0.2.16 trimmed the runtime rootfs and added a functional `hugin_executor` JPEG/GPano test to CI.
- v0.2.17 removed Python runtime files, unused Hugin tools/libraries and unused WX libraries, reducing the compressed rootfs to about 77 MiB.
- v0.2.18 moved the rootfs out of the APK into a versioned public DSH-artifacts Drive download; the APK now embeds only the runtime manifest.
- v0.2.19 renamed the app and repository folder to GPano Android / GPano-Android while keeping application ID `com.aio.gpano` and internal runtime paths unchanged.
