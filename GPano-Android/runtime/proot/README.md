# Android PRoot engine integration

GPano Android consumes the reusable Android library from [oonid/pr](https://github.com/oonid/pr), rather than compiling or maintaining a separate PRoot implementation.

## Integration model

- `:proot-engine` is included from `vendor/oonid-pr/android/proot-engine` as a local Gradle project.
- The upstream module supplies `ProotHost`, `ProotLauncher`, the JNI PTY bridge, and the native-library packaging layout.
- `scripts/build.sh --arch=arm64` builds the Android PRoot executable and loader with the upstream-pinned NDK r27c.
- `scripts/build-pr-cli.sh` builds the ARM64 Android `pr-cli` executable and stages `libpr-cli.so` in the engine module's `jniLibs` directory.
- GPano Android's small patch adapts the upstream Android library module to this project's AGP 8.7.3, Kotlin 2.0.21 and compileSdk 35. The patch fails closed if the upstream build file changes unexpectedly.

The upstream library API is consumed directly. GPano Android implements `ProotHost` with its own `filesDir/usr`, `filesDir/home`, package name and cache directory. It places the prebuilt Debian rootfs at:

`$APP_PREFIX/var/lib/pr/installed-rootfs/aio-gpano`

The upstream `pr-cli` expects that installed-rootfs layout. GPano Android creates `filesDir/usr/bin/pr-cli` as a symlink to the packaged `nativeLibraryDir/libpr-cli.so`; the engine then launches `pr-cli login aio-gpano -- ...`. The PRoot executable and loader are discovered by the upstream launcher from the executable's native-library directory.

## Android security detail

Do not replace this with `ProcessBuilder` executing a PRoot binary copied into `filesDir`. The upstream engine documents Android's W^X/SELinux restrictions and its `PROOT_LOADER` solution: executable payloads are packaged in `nativeLibraryDir`, while the rootfs remains app-private data. The Y700 still needs a real-device smoke test.

## Build

The engine is built by the reusable workflow `.github/workflows/gpano-proot-engine.yml`. It installs the compiler prerequisites, Rust for `aarch64-linux-android`, and runs `build-proot-engine.sh`. That script:

1. Shallow-clones `oonid/pr` at the exact commit recorded in `engine.lock` into a unique temporary workspace over HTTPS, using blob filtering where supported.
2. Rewrites public GitHub SSH-style submodule URLs (`git@github.com:` and `ssh://git@github.com:`) to HTTPS, so a GitHub SSH key is not required.
3. Syncs and fetches all source submodules recursively, including nested dependencies, with `--depth 1` and four parallel jobs. This avoids downloading full Git history for the main repository and its submodules.
4. Verifies the checked-out commit against `engine.lock`.
5. Applies the narrow Gradle compatibility patch.
6. Creates a unique temporary workspace. The complete upstream clone, recursive submodules, NDK archive and extraction, and all native compiler intermediates stay there.
7. Copies only the upstream Android Gradle module needed by `settings.gradle.kts`, the three built native libraries, and provenance/checksum manifests back into the project. The full Git checkout, submodule working trees, NDK and compiler outputs never enter the project folder.
8. Removes the entire temporary workspace automatically on success, failure or interruption. The pinned commit in `engine.lock` and the Gradle integration module/native payloads remain available as GitHub Actions cache/artifact outputs for subsequent APK builds.

The APK workflow checks its engine cache before calling this builder, so ordinary app changes do not rebuild the engine. The workflow uses a GitHub mirror for the upstream musl submodule only in CI because `git.musl-libc.org` is not consistently reachable from hosted runners; the submodule commit is still pinned by the upstream repository. The full engine source is fetched into temporary storage and discarded after each non-cached build. The pinned commit and generated SHA-256 manifests make the selected source and binaries auditable. `engine.lock` is committed with the project.

Other projects can call the reusable workflow directly; the workflow inputs select the tools repository/ref and artifact name. The artifact contains the staged Android Gradle module and its native payloads.

## Licensing

The upstream repository is multi-licensed. Its Android library code and scripts are MIT; its PRoot implementation is GPL-2.0-or-later; `pr-cli` is GPL-3.0-or-later; and its vendored dependencies retain their own licenses. Retain the upstream license and notice files alongside the staged module for distribution; the full checkout is temporary. GPano Android must retain required notices and make corresponding source available when distributing the GPL-covered binaries. This is a technical integration note, not legal advice.
