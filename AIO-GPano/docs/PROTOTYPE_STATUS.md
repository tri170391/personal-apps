# AIO GPano prototype status

## Project identity

- App label: **AIO GPano**
- Android application ID: **`com.aio.gpano`**
- Target ABI: **`arm64-v8a`**
- Independent project; existing GPano v1.1.29 is not modified.

## Runtime architecture

- Fixed Debian Trixie ARM64 rootfs, prepared and packaged on Windows/WSL2.
- Existing Android-native PRoot engine from `oonid/pr`, consumed through its `:proot-engine` Android library.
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
- Integration of the upstream `:proot-engine` Gradle module via a build-time checkout.
- WSL2 build script for upstream PRoot, loader and pr-cli ARM64 payloads.
- Debian rootfs Dockerfile, package manifest and smoke test.
- Runtime launcher using `ProotHost` and `ProotLauncher`, not direct ProcessBuilder execution of PRoot.
- Source commit lock and SHA-256 build manifest generation.

## Build variants (0.2.8-prototype)

- Debug APK build remains available through `03_build_debug_apk.bat`.
- Signed release APK build is available through `04_build_release_apk.bat` (`assembleRelease`) after local signing setup.
- Debug uses the `.debug` application ID suffix so it can coexist with the release application ID.

## Not yet demonstrated

- The user has verified on-device Debian installation and a successful runtime smoke test (exit code 0).
- The integrated UI/backend source has not yet been compiled into an APK in this environment.
- Full panorama processing, cancellation, SAF/MediaStore output publication, embedded GPano metadata and performance remain unverified on the Lenovo Legion Y700.

## Acceptance criteria

1. Run `01_build_runtime.bat` on Windows with WSL2 Ubuntu, Docker Buildx and Rust installed.
2. Verify the pinned `oonid/pr` source checkout and three ARM64 engine payloads.
3. Build the APK and confirm application ID `com.aio.gpano`.
4. Install beside the existing GPano app.
5. Confirm first-launch rootfs extraction succeeds.
6. Run the Debian/Hugin smoke test through `ProotLauncher`.
7. Verify the original processing flow on-device: one TIFF per job, standard `hugin_executor -s -t … -p …`, PTO output directives `#hugin_outputImageType jpg` and `#hugin_outputJPEGQuality 90`, Hugin-generated embedded GPano metadata, and no separate metadata-writing step.


## Persistent artifact policy

- Existing rootfs archive is retained when its input fingerprint and SHA-256 match.
- Existing PRoot engine checkout, commit lock and staged binaries are retained and reused when the build recipe and payload hashes match.
- Docker and Gradle caches are not removed by runtime builds.
- `cleanup.ps1 -BuildOutputs` removes only build outputs.
- `cleanup.ps1 -RuntimeBuilds` explicitly removes generated rootfs/engine payloads so they can be regenerated after intentional runtime changes; it preserves source checkout and version lock.
- `package-source.ps1` creates `AIO-GPano-source.zip` with `AIO-GPano/` as the archive root and includes already-prepared runtime payloads and upstream library source if present.


## Processing correction (0.2.5-prototype)

- Restores the original Termux app's standard `hugin_executor -s -t THREADS -p PREFIX JOB_PTO` invocation.
- Restores the exact Termux v10.8 / Android v1.1.29 PTO template: `n"TIFF_m c:LZW r:CROP"` plus `#hugin_outputImageType jpg` and `#hugin_outputJPEGQuality 90`.
- Removes the custom `nona_only.executor` and all app-level ExifTool calls/metadata validation. Hugin's generated JPEG is retained as the authoritative output, including its embedded GPano metadata.
- The Debian rootfs still includes the ExifTool package as part of the Hugin runtime environment; AIO does not invoke it as a separate processing step or require its executable in app-level checks.
- Shell syntax and rootfs smoke-test syntax were checked. APK compilation and device processing have not been run in this environment.


## Release build addition (0.2.8-prototype)

- Adds an explicit Gradle release build type with code/resource shrinking disabled pending validated ProGuard rules for the PRoot/runtime integration.
- Adds `04_build_release_apk.bat`, which requires a configured local signing key and stages the signed APK in `dist`.
- Updates debug artifact naming to the current project version.
- Release build has not been executed in this environment.


## Release signing (0.2.8-prototype)

- Configures the Gradle `release` build type with a local owner-managed signing key loaded from the root `keystore.properties` file.
- Adds `(existing GPano signing key in %USERPROFILE%\.gpano\release.keystore)` to create a persistent `release-keystore.jks` and local password properties interactively.
- `04_build_release_apk.bat` now refuses to build without signing material and stages the signed `app-release.apk`.
- The keystore and password file are excluded from source archives by `.gitignore` and `package-source.ps1`; they must be backed up securely by the owner.
- Release APK build has not been executed in this environment.


## Shared release signing (0.2.8-prototype)

- AIO reuses the existing GPano-Android keystore at `%USERPROFILE%\.gpano\release.keystore`, alias `gpano-release`.
- `04_build_release_apk.bat` prompts for the existing passwords, sets the same `GPANO_*` environment variables used by GPano-Android, builds the signed release, and verifies it with `apksigner`.
- AIO does not generate a separate signing key or persist passwords in the AIO project.


## v0.2.12 prototype change — one PRoot session per batch

Batch processing now creates one PRoot session for the entire batch. Each image remains an independent Hugin job script, but the guest-side scheduler launches those scripts in bounded concurrent groups inside that single PRoot session. Per-image stdout/stderr and exit status are collected separately, and the existing per-image output validation and Android publication path are retained. The concurrency setting still controls the number of simultaneous Hugin jobs (1–4); it no longer controls the number of PRoot sessions.

This is an architectural experiment intended to remove multiple independent PRoot sessions as a variable in intermittent metadata-stage failures. It does not establish that PRoot concurrency caused those failures.


## v0.2.13 prototype change — live per-job progress

The single-PRoot batch scheduler now emits each job's log and completion event immediately when that job finishes, rather than buffering all job output until the entire batch exits. A guest-side atomic directory lock keeps each job's BEGIN/log/RESULT event block together on the shared PRoot output stream. The Android runtime forwards output lines as they arrive; the processing screen updates its completed count, success/failure totals, activity log, and JPEG previews per completed job. Completed JPEGs are published as soon as their individual job reports success. The one-PRoot-per-batch architecture, bounded concurrency, original input paths, Hugin invocation, PTO settings, and metadata behavior are unchanged.

This is a source update. A Gradle/APK build and device test are still required.


## v0.2.15 — cleanup correctness and cancellation safety

- Temporary-path validation now uses the installed application ID, so the `.debug` variant and the release variant both use their own `files/temp` workspace.
- Each job records its process-group ID in `files/temp/active`; the job's exit trap removes the marker. Cancellation sends TERM to those process groups and waits for them to stop before the scheduler exits and cleanup runs.
- The batch scheduler checks a cancellation flag before launching another job and terminates remaining job process groups from its exit trap.
- Workspace cleanup is synchronized, and covers startup, batch start, batch end, failure, timeout and cancellation without touching the Debian rootfs or published outputs.

This is a source update. A Gradle/APK build and device test are still required.
