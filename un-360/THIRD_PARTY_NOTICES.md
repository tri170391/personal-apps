# Un-360 third-party notices

Original Un-360 source is licensed under **GPL-3.0-or-later**; see
[LICENSE](LICENSE). This file does not relicense third-party components;
their own licence terms remain in force.

## Rust core and bridge

The Android build statically compiles the Rust core and `flutter_rust_bridge`
bridge. The main components are:

- **LittleCMS 2** via the `lcms2` 6.3.0 and `lcms2-sys` 4.2.0 crates — MIT.
  LittleCMS is copyright Marti Maria Saguer. It is built as a static library
  and used for ICC transforms. See
  [THIRD_PARTY_LICENSES/LittleCMS-LICENSE.txt](THIRD_PARTY_LICENSES/LittleCMS-LICENSE.txt).
- **MozJPEG/libjpeg-turbo** via the `mozjpeg` 0.10.13 and `mozjpeg-sys` 2.2.3
  crates — the wrapper is IJG and the sys crate is `IJG AND Zlib AND BSD-3-Clause`. It is
  statically built and used for full-resolution JPEG decode and encode. The
  required acknowledgment is: **"This software is based in part on the
  work of the Independent JPEG Group."** See
  [THIRD_PARTY_LICENSES/MozJPEG-LICENSE.txt](THIRD_PARTY_LICENSES/MozJPEG-LICENSE.txt)
  and [THIRD_PARTY_LICENSES/Zlib-LICENSE.txt](THIRD_PARTY_LICENSES/Zlib-LICENSE.txt).
- `jpeg-encoder` 0.7.1 — (MIT OR Apache-2.0) AND IJG. This is a
  development-only dependency used to build synthetic JPEG fixtures; it is
  not part of the release app. Its fdct code is derived from the
  Independent JPEG Group's software. See
  [THIRD_PARTY_LICENSES/IJG-LICENSE.txt](THIRD_PARTY_LICENSES/IJG-LICENSE.txt).
- `roxmltree` 0.20.0 — MIT OR Apache-2.0.
- `thiserror` 2.0.30 — MIT OR Apache-2.0.
- **wgpu** 31.0.1 (including `wgpu-core`, `wgpu-hal`, `wgpu-types`,
  `wgpu-naga-bridge`, `naga`, `naga-types` and platform backend crates) —
  MIT OR Apache-2.0. Shared GPU device/compute backend: Metal on Apple
  targets and Vulkan on Android/Linux. Transitive crates and backend
  dependencies are listed in the appendix.
- **pollster** 0.3.0 — Apache-2.0/MIT. Small blocking executor used for wgpu
  instance/device initialization.
- `flutter_rust_bridge` 2.13.0 — MIT.
- The complete Cargo.lock-pinned dependency list, including transitive and
  build-time crates, is in
  [THIRD_PARTY_LICENSES/rust-dependencies.md](THIRD_PARTY_LICENSES/rust-dependencies.md).
  Copies of the standard MIT, Apache-2.0 and Unicode DFS licence texts, plus
  the IJG, MozJPEG, Zlib and LittleCMS licence files, are in the same
  directory.

The versions above were read from `un-360/app/rust/Cargo.lock` on
2027-01-01. When updating a crate, re-check its upstream licence and update
this file and the appendix.

## Flutter, Dart and Android components

The app uses the Flutter SDK and Dart runtime (BSD-3-Clause) and these Dart
packages:

- `material_ui` — BSD-3-Clause
- `file_picker` — MIT
- `shared_preferences` — BSD-3-Clause
- `path_provider` — BSD-3-Clause
- `flutter_rust_bridge` — MIT
- `cupertino_icons` — MIT
- `flutter_lints` (development only) — BSD-3-Clause

Transitive Dart/Flutter packages are resolved by `pubspec.lock`, and the
Flutter build carries its generated licence notices asset for the SDK and
Dart packages. AndroidX and Kotlin components used by the Android host are
Apache-2.0. The build also uses Gradle, the Android SDK and the NDK as
build tools; those tools are not part of the app's original source.

## Resampling attribution

The EWA LanczosSharp implementation follows the published ImageMagick
resampling guidance and the J1 Bessel approximation in ImageMagick's
`MagickCore/resize.c`. ImageMagick is copyright ImageMagick Studio LLC and is
distributed under the ImageMagick License. A copy is included at
[THIRD_PARTY_LICENSES/ImageMagick-LICENSE.txt](THIRD_PARTY_LICENSES/ImageMagick-LICENSE.txt).

## Scope

This is an engineering notice list, not legal advice. The GPL-3.0-or-later
app source and the third-party terms allow the distribution; no listed
component is known to impose a conflicting licence. Keep upstream licence
files with any runtime or source redistribution that includes them.
