# AIO GPano status

## Project identity

- App label: **AIO GPano**
- Android application ID: **`com.aio.gpano`**
- Target ABI: **`arm64-v8a`**
- Independent project; existing GPano v1.1.29 is not modified.

## Runtime architecture

- Fixed Debian Trixie ARM64 rootfs, built by the reusable `gpano-rootfs` GitHub Actions workflow.
- Existing Android-native PRoot engine from `oonid/pr`, built by the reusable `gpano-proot-engine` workflow at the commit pinned in `runtime/proot/engine.lock`.
- Upstream `ProotHost` / `ProotLauncher` APIs and native PTY bridge.
- No Termux app, RUN_COMMAND service, package installation or runtime downloads.
- First launch extracts the bundled rootfs into the `pr-cli` installed-rootfs layout.
- The app runs a smoke test through `pr-cli login aio-gpano`.

## Implemented in source

- New Android application identity and Compose panorama-processing UI ported from GPano Android 1.1.29.
- Batch TIFF selection, preparation, worker/thread controls, progress/ETA, activity logs, dual previews, cancellation, and non-empty final JPEG checks.
- Runtime adapter replacing Termux RUN_COMMAND with the bundled Debian/PRoot command session.
- Shared-storage input access through the engine's `/storage` bind; app-private output staging followed by SAF/MediaStore publication.
- First-launch rootfs extraction and integrity checks.
- Integration of the upstream `:proot-engine` Gradle module from the pinned engine build.
- Runtime launcher using `ProotHost` and `ProotLauncher`, not direct ProcessBuilder execution of PRoot.
- Source commit lock and SHA-256 build manifest generation.
- Android build-time temporary paths and cancellation cleanup using `files/temp`.

## Build and CI

- `.github/workflows/gpano-android.yml` orchestrates app builds. It checks the Actions caches before calling runtime builders.
- `.github/workflows/gpano-rootfs.yml` builds the rootfs only when its cache key is missing or when manually dispatched.
- `.github/workflows/gpano-proot-engine.yml` builds the engine only when its cache key is missing or when manually dispatched; it is reusable by other repositories.
- The debug APK is signed with the debug key and verified with `apksigner`.
- The release APK is signed only when the optional GPano release-key secrets are configured; otherwise it is explicitly named `*-release-unsigned.apk`.
- Source archives are generated from the exact Git commit with top-level `AIO-GPano/`.

A successful GitHub Actions run on commit `88a583e` built the Debian rootfs, pinned PRoot engine, debug APK and unsigned release APK. The debug APK passed `apksigner` verification. Subsequent workflow changes are verified by the run shown on GitHub; device testing remains outstanding.

## Not yet demonstrated on device

- Full panorama processing on the Lenovo Legion Y700.
- Single-image and multi-image batches using original shared-storage TIFF paths.
- Cancellation, force-stop recovery and restart cleanup behavior.
- SAF and MediaStore publication of final JPEGs.
- Embedded GPano metadata verification on produced JPEGs.
- Resolution of the intermittent metadata-stage failure; CI compilation alone does not establish that.

## Acceptance criteria

1. GitHub Actions builds the rootfs and the pinned engine, and the APK workflow succeeds.
2. The debug APK installs beside the existing GPano app.
3. First-launch rootfs extraction succeeds.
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
- The source archive is produced from Git, so generated runtime files are not mixed into source control.

## Historical notes

- v0.2.12 introduced one PRoot session per batch.
- v0.2.13 added live per-job progress.
- v0.2.14 introduced the centralised `files/temp` workspace.
- v0.2.15 corrected temporary-path handling for debug builds and made cancellation wait for job process groups before cleanup.
- The legacy Windows/WSL batch and PowerShell build scripts were removed in the GitHub Actions migration.
