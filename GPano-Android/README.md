# GPano Android — standalone Android panorama app

GPano Android is the Android counterpart to GPano Windows. It is a separate application and does not replace or modify the original GPano app.

| Property | Value |
|---|---|
| App name | GPano Android |
| Application ID | `com.aio.gpano` |
| Version | `0.2.20` |
| ABI | `arm64-v8a` |
| Runtime | Prebuilt Debian Trixie ARM64 + Android PRoot engine |
| Image scope | JPEG/TIFF input; JPEG output |

GPano Android ports the original Termux GPano 1.1.29 processing UI to a downloaded Debian/PRoot runtime and restores the original Hugin processing invocation.

## Architecture

- Android app: Kotlin + Jetpack Compose.
- Linux environment: fixed Debian ARM64 root filesystem, built by GitHub Actions with Docker Buildx and QEMU.
- PRoot: existing Android engine from [`oonid/pr`](https://github.com/oonid/pr), integrated through its `:proot-engine` Android library.
- Processing tools: Debian `hugin-tools` and Enblend. Hugin writes the final JPEG and its embedded GPano metadata.
- Runtime behavior: first launch downloads the versioned rootfs archive from the public DSH-artifacts Google Drive folder, verifies its SHA-256, extracts it and deletes the downloaded archive. Subsequent launches use the installed runtime offline. The APK contains only a small runtime manifest, not the rootfs. No APT, Termux installation or package installation occurs on the device.
- Orientation: landscape-only, with sensor-driven normal/reverse landscape rotation (a 180° flip). The Activity handles orientation and screen-size configuration changes so an in-progress batch is not recreated by the flip.

The upstream engine supplies the Android-native PRoot executable, loader, `pr-cli`, and PTY JNI bridge. GPano Android implements its `ProotHost` interface and uses `ProotLauncher` to run `pr-cli login aio-gpano`. The fixed rootfs is placed in the directory layout expected by `pr-cli`:

`$APP_PREFIX/var/lib/pr/installed-rootfs/aio-gpano`

This is important: do not replace the upstream engine with a plain `ProcessBuilder` call to a PRoot binary extracted into `filesDir`. Android W^X/SELinux restrictions require the upstream native-library/loader arrangement described in its documentation.

## GitHub Actions build

Building and packaging are handled by GitHub Actions. The repository does not require Windows, WSL2 or local Android SDK scripts.

The workflows are:

| Workflow | Purpose | Trigger |
|---|---|---|
| [`.github/workflows/gpano-android.yml`](https://github.com/tri170391/personal-apps/blob/main/.github/workflows/gpano-android.yml) | Checks runtime caches, builds and verifies the signed release APK and uploads that APK | App/runtime build-input changes, workflow changes, manual dispatch |
| [`.github/workflows/gpano-rootfs.yml`](https://github.com/tri170391/personal-apps/blob/main/.github/workflows/gpano-rootfs.yml) | Reusable Debian ARM64 rootfs builder | Called on a rootfs cache miss, or manual dispatch |
| [`.github/workflows/gpano-proot-engine.yml`](https://github.com/tri170391/personal-apps/blob/main/.github/workflows/gpano-proot-engine.yml) | Reusable Android PRoot engine builder | Called on an engine cache miss, or manual dispatch |

The APK workflow does not rebuild the rootfs or PRoot engine for ordinary app changes. It first checks the Actions caches. A runtime component is built only when its cache key is missing, meaning one of these inputs changed:

- **Rootfs:** `runtime/rootfs/Dockerfile`, `template.pto`, `smoke-test.sh`, `build-rootfs.sh`.
- **PRoot engine:** `runtime/proot/engine.lock`, `build-proot-engine.sh`, `patch-upstream-engine.py`.

When a component is rebuilt, its artifact is uploaded and its cache is updated. The APK job then consumes that artifact; otherwise it restores the cached component. The two runtime builders are separate reusable workflows, so other projects can call them directly.

Example for another repository:

```yaml
jobs:
  proot-engine:
    uses: tri170391/personal-apps/.github/workflows/gpano-proot-engine.yml@main
    with:
      tools_repository: tri170391/personal-apps
      tools_ref: main
      artifact_name: my-proot-engine
```

The workflow uses GitHub-hosted Ubuntu runners with JDK 17, Android SDK Platform 35, Build Tools 35.0.0, NDK 27.0.12077973, CMake 3.22.1 and Gradle 8.9. Runtime preparation uses temporary directories and removes its working files on success, failure or interruption. The rootfs archive and checksums remain Actions build inputs/caches; the signed release APK is delivered as a workflow artifact. Before packaging, the same workflow publishes a versioned runtime archive to the public DSH-artifacts Google Drive folder and embeds its file ID, SHA-256 and size in the APK manifest.

### Workflow artifacts

The signed-release workflow uploads only:

- `GPano-Android-<version>-release.apk`

The workflow also publishes a runtime asset to `GPano-Android/runtime/` in DSH-artifacts. That is a runtime build product, not a second APK artifact.

The workflow prints the APK SHA-256 to the job log and verifies the release signature with `apksigner`. Debug, unsigned release and source ZIP artifacts are no longer produced or delivered. The source is maintained in the GitHub repository.

### Release signing

The existing personal GPano release key is reused. The release key and passwords are not stored in the repository. Configure these repository secrets on GitHub:

- `ANDROID_KEYSTORE_BASE64` — base64-encoded `release.keystore`
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD`

The workflow maps these to the `GPANO_KEY*` environment variables consumed by the Gradle build. Equivalent `GPANO_KEYSTORE_BASE64`, `GPANO_KEYSTORE_PASSWORD`, `GPANO_KEY_ALIAS` and `GPANO_KEY_PASSWORD` secrets are also accepted. All four values are required: the workflow fails before building if any is missing, and it fails if Gradle does not produce a signed `app-release.apk`. No new signing key is generated by the workflow.

### Upstream engine source pinning

`runtime/proot/engine.lock` records the exact `oonid/pr` commit. The engine builder checks out that commit, initializes its recursive submodules, builds PRoot, its loader and `pr-cli`, and stages the native payloads into the upstream `:proot-engine` module's `jniLibs/arm64-v8a` directory. The upstream library is included directly by Gradle from `vendor/oonid-pr/android/proot-engine`.

A small fail-closed patch adapts the upstream Android library module to GPano Android's AGP 8.7.3 / Kotlin 2.0.21 / compileSdk 35 project. The native engine source and public Kotlin API are otherwise consumed from upstream. Update the lock file deliberately when selecting a new engine commit.

### Runtime build implementation

The reusable workflows call the checked-in Linux build scripts:

- `runtime/rootfs/build-rootfs.sh`
- `runtime/proot/build-proot-engine.sh`

They are implementation details of the Actions workflows, not separate local build entry points. The Android app does not compile, download or install Linux packages at runtime.

## App behavior

1. First launch downloads the versioned Debian rootfs from DSH-artifacts, verifies its SHA-256, and extracts it into app-private storage while deleting the downloaded archive.
2. The app verifies Hugin executor, Nona and Enblend inside Debian.
3. The integrated GPano UI selects TIFF inputs, prepares batches and launches the standard `hugin_executor -s -t … -p …` job through the upstream `ProotLauncher` API. The single-image PTO retains `n"TIFF_m c:LZW r:CROP"` and the original Hugin JPEG output directives; Hugin produces the final JPEG and embeds the GPano metadata itself. GPano Android does not run a custom executor, a separate ExifTool metadata-writing step, or a TIFF-to-JPEG conversion.
4. Inputs are read from shared storage through the engine's `/storage` bind. Outputs are generated in app-private storage, then published to a selected SAF folder or `Download/GPano/Output` via MediaStore.
5. No Termux package, service, app or permission is involved.

## Current status and acceptance criteria

See [`docs/STATUS.md`](docs/STATUS.md).

GitHub Actions has built the Debian rootfs, the pinned PRoot engine and the signed release APK successfully. The release APK is verified with `apksigner` before upload. This is the only APK artifact delivered.

The user confirmed that the v0.2.18 release was tested on the Lenovo Legion Y700 and worked successfully, including installation, runtime download/extraction and the panorama-processing flow. The v0.2.19 rename build and v0.2.20 rotation build are CI-verified; device confirmation of v0.2.20's 180-degree rotation is pending.

Dedicated edge-case verification is still useful for multi-image batches, cancellation, force-stop recovery, SAF/MediaStore publication and the intermittent metadata-stage failure. Those are not established by the successful primary path alone.

The intermittent metadata-stage failure reported in earlier versions has not been proven resolved by GitHub Actions compilation alone.

## Licensing and notices

GPano Android's original source is licensed under **GPL-3.0-or-later**; see
[LICENSE](LICENSE). The upstream `oonid/pr` project is multi-licensed: its
Android library/scripts are MIT, its PRoot implementation is
GPL-2.0-or-later, `pr-cli` is GPL-3.0-or-later, and vendored dependencies
retain their own licenses. The Debian rootfs packages likewise retain their
own licenses.

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and
[SOURCE_AVAILABILITY.md](SOURCE_AVAILABILITY.md). Retain required notices and
provide corresponding source when distributing GPL-covered binaries. This is a
technical notice, not legal advice.

## Android rootfs archive compatibility

The rootfs build expands Docker-exported hard links and repacks them as independent regular files before gzip compression. Android applications cannot create hard links under the untrusted-app SELinux policy, even in app-private storage. Debian symbolic links are preserved. The build artifact remains `rootfs-arm64.tar.gz.bin`; it is published to Drive as a versioned `.tar.gz`, downloaded by the app, and deleted after extraction.

## Integrated GPano processing UI

The integrated UI ports the original Termux GPano 1.1.29 Compose workflow into the independent `com.aio.gpano` application and replaces the Termux RUN_COMMAND bridge with the downloaded Debian/PRoot runtime. The UI retains multi-file selection, batch preparation, worker/thread controls, progress and ETA, diagnostics, two output previews, cancellation, and final JPEG output checks.

Selected TIFFs are read from Android shared storage through the PRoot engine's `/storage` bind. Hugin writes completed JPEGs, including their embedded GPano metadata, to GPano Android's app-private output staging directory; Android then publishes them to the selected Storage Access Framework folder or to `Download/GPano/Output` through MediaStore. No Termux installation, permission, or package setup is used.

The existing runtime smoke test does not prove full Hugin processing or storage-provider behavior; verify those on the Y700.

## Build system history

- Legacy Windows batch/PowerShell build, signing setup, cleanup and source-packaging scripts were removed in the GitHub Actions migration.
- Runtime artifacts are now produced by reusable GitHub workflows and retained through Actions caches/artifacts.
- The Android workflow now delivers only the signed release APK; source archives and debug/unsigned APK artifacts are no longer produced.

## v0.2.20 — reverse-landscape rotation

- Allowed the landscape UI to flip between normal and reverse landscape (180°) on tablets and other devices that support it, using `sensorLandscape` while still blocking portrait orientation.
- Declared `orientation|screenSize` configuration handling on `MainActivity` so a 180° flip does not recreate the Activity or discard in-progress UI/batch state.
- No runtime or rootfs changes; an existing installed runtime is reused.
- CI run [52272643758](https://github.com/tri170391/personal-apps/actions/runs/52272643758) passed for commit `22178f1`; the signed APK is `GPano-Android-0.2.20-release.apk`.

## v0.2.19 — renamed to GPano Android

- Renamed the application and repository folder to **GPano Android** / `GPano-Android`, matching the separate `GPano-Windows` desktop app.
- APK and Actions artifact names are now `GPano-Android-<version>-release.apk`; the public Drive folder is `GPano-Android/`.
- The Android application ID remains `com.aio.gpano` and the internal `aio-gpano` runtime layout is unchanged, preserving installed-app updates and existing runtime data.
- The v0.2.18 runtime-download behavior is unchanged. The v0.2.19 rootfs rebuild produced a new runtime SHA-256, so devices updating from v0.2.18 download the new runtime once; an existing matching runtime is reused without downloading.

## v0.2.18 — runtime downloaded from DSH-artifacts

- Removed the compressed Debian rootfs from the APK. The APK now contains only a small `runtime.json` manifest.
- The release workflow publishes the versioned rootfs archive to the public DSH-artifacts Google Drive folder and injects its Drive file ID, SHA-256 and byte size into `runtime.json` before building the APK.
- On first launch, or when the runtime SHA-256 changes, the app downloads the archive over HTTPS, verifies its SHA-256 and size, extracts it into app-private staging, activates it atomically and deletes the downloaded archive.
- The installed runtime ID is recorded in app-private storage; unchanged runtimes are reused without downloading again.
- The app now requires the Android Internet permission. First launch and runtime-version changes require network access; processing uses the installed runtime without further downloads.
- Interrupted downloads and install staging are cleaned up on the next startup.
- The base APK no longer carries the ~77 MiB rootfs archive. The signed release APK is now about 41.5 MiB; the runtime download is 77.0 MiB and the expanded runtime is 258.0 MiB (about 300 MiB long-term after setup).
- The public Drive download was verified independently: the runtime file downloaded over HTTPS and matched the manifest SHA-256. The APK contains `runtime.json` and no rootfs asset.

## v0.2.17 — second rootfs trim

- Removed the Python standard library, Python packages and Python executables while retaining `libpython3.13.so`, which `hugin_python_interface` links at load time.
- Removed Hugin command-line tools not used by the normal `hugin_executor -s` pipeline, plus their unused `libceleste`, `libicpfindlib`, `liblocalfeatures` libraries.
- Removed WX libraries outside the `hugin_executor` dependency closure (STC, RichText, propGrid, AUI, ribbon, net and advanced libraries).
- Removed Perl CORE headers, ExifTool POD documentation and the Geolocation database.
- The compressed rootfs fell from 96.1 MiB to 77.1 MiB; the expanded filesystem fell from 320.9 MiB to 258.0 MiB. The functional `hugin_executor` JPEG/GPano test still passes.

## v0.2.16 — smaller rootfs

- Removed build-time package tooling (APT/dpkg/systemd/DBus data and binaries) from the runtime rootfs after the package manifest is recorded.
- Removed GUI-only Hugin resources, the Celeste model, icons, MIME data, fonts, X11/GTK data, manuals and non-copyright documentation.
- Kept the standard `hugin_executor`, `nona`, `enblend`, ExifTool, required shared libraries and Hugin assistant/output definitions.
- Added a CI rootfs functional test that creates a synthetic TIFF, runs `hugin_executor -s`, verifies a JPEG is produced and verifies GPano metadata survives the pipeline.
- The compressed rootfs fell from 119.2 MiB to 96.1 MiB; the expanded filesystem fell from 393.8 MiB to 320.9 MiB in this pass.

## v0.2.12 — one PRoot session per batch

Batch processing now creates one PRoot session for the entire batch. Each image remains an independent Hugin job script, but the guest-side scheduler launches those scripts in bounded concurrent groups inside that single PRoot session. Per-image stdout/stderr and exit status are collected separately, and the existing per-image output validation and Android publication path are retained. The concurrency setting still controls the number of simultaneous Hugin jobs (1–4); it no longer controls the number of PRoot sessions.

This is an architectural experiment intended to remove multiple independent PRoot sessions as a variable in intermittent metadata-stage failures. It does not establish that PRoot concurrency caused those failures.

## v0.2.13 — live per-job progress

The single-PRoot batch scheduler now emits each job's log and completion event immediately when that job finishes, rather than buffering all job output until the entire batch exits. A guest-side atomic directory lock keeps each job's BEGIN/log/RESULT event block together on the shared PRoot output stream. The Android runtime forwards output lines as they arrive; the processing screen updates its completed count, success/failure totals, activity log, and JPEG previews per completed job. Completed JPEGs are published as soon as their individual job reports success. The one-PRoot-per-batch architecture, bounded concurrency, original input paths, Hugin invocation, PTO settings, and metadata behavior are unchanged.

## v0.2.14 — centralised temporary-work cleanup

- Use `files/temp` as the single workspace for batch scheduler files, per-image Hugin work directories, and private output JPEG staging.
- Remove stale temporary contents once when the app process starts, before each batch, and after each batch (including failure and cancellation paths).
- Publish completed JPEGs to the selected destination before batch-end cleanup removes their private staging copies.
- Keep persistent runtime files, the user's PTO template, and preferences outside the temporary workspace. Batch scheduler and per-job scripts are transient and stay inside `files/temp`, where they are included in cleanup.

## v0.2.15 — cleanup correctness and cancellation safety

- Resolve the private temporary-workspace checks from the installed application ID instead of hardcoding `com.aio.gpano`. The debug variant (`com.aio.gpano.debug`) therefore uses `files/temp` correctly instead of being rejected before Hugin starts.
- Register each active Hugin job's process group in `files/temp/active` and remove the marker from the job's exit trap. Cancellation now terminates those process groups and waits for them to stop before the scheduler exits and the workspace is cleared.
- Stop the batch scheduler from launching another queued job after a cancellation request, and make its exit trap terminate any remaining job process groups before removing the batch directory.
- Guard temporary-workspace cleanup against overlapping calls. Startup, batch-start, batch-end, failure, timeout and cancellation cleanup all target the same `files/temp` workspace; the rootfs and published outputs are not touched.
