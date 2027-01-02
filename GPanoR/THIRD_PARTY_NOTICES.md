# GPanoR third-party notices

Original GPanoR source is licensed under **GPL-3.0-or-later**; see
[LICENSE](LICENSE). This file does not relicense third-party components;
their own licence terms remain in force.

## Rust core and CLI

The core, CLI and Android JNI bridge compile the Rust crates below; the Android
shell links the same core. The main components are:

- **LittleCMS 2** via the `lcms2` 6.3.0 and `lcms2-sys` 4.2.0 crates — MIT.
  LittleCMS is copyright Marti Maria Saguer. It is used for ICC transforms.
  See [THIRD_PARTY_LICENSES/LittleCMS-LICENSE.txt](THIRD_PARTY_LICENSES/LittleCMS-LICENSE.txt).
- **MozJPEG** via the `mozjpeg` 0.10.13 and `mozjpeg-sys` 2.2.3 crates — the
  wrapper is IJG and the sys crate is `IJG AND Zlib AND BSD-3-Clause`. It is
  used for JPEG encoding. The required acknowledgment is: **"This software
  is based in part on the work of the Independent JPEG Group."** See
  [THIRD_PARTY_LICENSES/MozJPEG-LICENSE.txt](THIRD_PARTY_LICENSES/MozJPEG-LICENSE.txt),
  [THIRD_PARTY_LICENSES/IJG-LICENSE.txt](THIRD_PARTY_LICENSES/IJG-LICENSE.txt) and
  [THIRD_PARTY_LICENSES/Zlib-LICENSE.txt](THIRD_PARTY_LICENSES/Zlib-LICENSE.txt).
- **wgpu** 31.0.1 (including `wgpu-core`, `wgpu-hal`, `wgpu-types`, `naga`
  and backend crates) — MIT OR Apache-2.0. Shared GPU device/compute backend
  for the default remap; Vulkan is used on Linux/Android and other backends
  are available per target. Transitive crates are listed in the appendix.
- `pollster` 1.0.3 — MIT OR Apache-2.0. Blocking executor used for wgpu
  instance/device initialization.
- `bytemuck` 1.25.2 — Zlib OR Apache-2.0 OR MIT. GPU buffer casts.
- `tiff` 0.11.3 — MIT. TIFF input decoding.
- `exifkit` 0.3.0 — MIT. EXIF read/encode for metadata transfer.
- `xmpkit` 0.1.6 — MIT OR Apache-2.0. XMP read/merge for metadata transfer.
- `serde` 1.0.230, `serde_json` 1.0.158, `sha2` 0.11.3, `thiserror` 2.0.31 and
  `ctrlc` 3.5.4 — MIT OR Apache-2.0. Manifest, hashing and CLI support.
- `jni` 0.21.1 — MIT/Apache-2.0. JNI bindings for the Android shell bridge;
  its transitive crates are in the appendix.
- `unicode-ident` 1.0.27 — `(MIT OR Apache-2.0) AND Unicode-3.0`; used by
  proc-macro build dependencies. See
  [THIRD_PARTY_LICENSES/Unicode-3.0.txt](THIRD_PARTY_LICENSES/Unicode-3.0.txt).
- `libloading` 0.8.9 — ISC; dynamic backend loading. See
  [THIRD_PARTY_LICENSES/ISC-LICENSE.txt](THIRD_PARTY_LICENSES/ISC-LICENSE.txt).
- The complete Cargo.lock-pinned dependency list, including transitive and
  build-time crates, is in
  [THIRD_PARTY_LICENSES/rust-dependencies.md](THIRD_PARTY_LICENSES/rust-dependencies.md).
  Copies of the standard MIT, Apache-2.0, Zlib, IJG, MozJPEG, LittleCMS,
  ImageMagick, ISC, Unicode 3 and Unlicense texts are in the same directory.

The versions above were read from `GPanoR/Cargo.lock` and Cargo metadata on
2027-01-02. When updating a crate, re-check its upstream licence and update
this file and the appendix.

## Resampling attribution

The EWA LanczosSharp implementation follows the published ImageMagick
resampling guidance and the J1 Bessel approximation in ImageMagick's
`MagickCore/resize.c`. ImageMagick is copyright ImageMagick Studio LLC and
is distributed under the ImageMagick License. A copy is included at
[THIRD_PARTY_LICENSES/ImageMagick-LICENSE.txt](THIRD_PARTY_LICENSES/ImageMagick-LICENSE.txt).

## Build and test tools

GitHub Actions, the Rust toolchain, Cargo, and Mesa lavapipe/Vulkan are used
to build and test the core and CLI. Mesa is a CI test dependency and is not
part of the GPanoR application. The Android shell is built with the Android
SDK/NDK, Gradle, the Android Gradle Plugin and Kotlin; those build tools are
not part of the Rust core. Its runtime AndroidX, Compose, Material, Kotlin
standard-library and coroutine dependencies are listed below. The Android
shell's JVM diagnostics tests use JUnit 4.13.2 and Hamcrest Core 1.3; these are
test/CI dependencies fetched by Gradle and are not packaged in the APK.

## GPanoR Android shell

- The shell's dark Compose presentation and setup/processing/results flow
  follow GPano Android (`com.aio.gpano`), which is licensed GPL-3.0-or-later.
  The launcher icon is new artwork derived from the GPano icon with a stylized
  R. No GPano Android runtime, rootfs, PRoot, Hugin or ExifTool code or data is
  packaged.
- AndroidX Compose, Activity, Lifecycle, DocumentFile and Core; Material 3 and
  Material Icons Extended; the Kotlin standard library; and
  `kotlinx-coroutines-android` — Apache-2.0. The Apache-2.0 licence text is in
  [THIRD_PARTY_LICENSES/Apache-2.0.txt](THIRD_PARTY_LICENSES/Apache-2.0.txt).
## Scope

This is an engineering notice list, not legal advice. Keep upstream licence
files and this notice with source and binary distributions; do not remove or
replace third-party notices when adding code or build steps.
