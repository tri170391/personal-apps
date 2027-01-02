# GPanoR Android shell

GPanoR is the successor to GPano Android. This shell is a new Kotlin/Compose app
(`com.aio.gpanor`) that uses the portable Rust GPanoR core shipped as
`libgpanor_android.so` inside the APK. It does not download a rootfs and does not
run PRoot, Hugin, or ExifTool.

## Behaviour

- Pick one or more TIFFs with the Android document picker, choose an output
  folder, and run the fixed v0 camera/lens profile.
- Seekable local SAF inputs are passed to the Rust core as open descriptors via
  JNI; the core duplicates each descriptor for every read. The large source TIFF
  is never copied or reopened through scoped storage. Cloud/non-seekable
  providers fall back to an app-private staging copy. The temporary
  input/output work directory is removed when the batch ends. Finished JPEGs
  are copied through app-private staging, so there are no broad storage
  permissions and no silent overwrites.
- The overwrite-existing toggle is saved in app preferences and persists across
  batches and app restarts.
- Rendering requests a high-performance GPU adapter via wgpu and falls back to
  CPU if unavailable; the Diagnostics report records the backend and fallback
  reason. File processing still runs one file at a time. CPU fallback EWA
  rendering uses the available CPU cores for independent output rows, and GPU
  tile planning and source-window packing also use the available cores. TIFF
  decode, metadata extraction, colour-LUT construction, file hashing and JPEG
  encoding remain single-threaded.
- Processing runs in the activity's foreground coroutine. There is no batch
  service, notification or process-death resume; keep GPanoR open while a batch
  runs.
- The app uses edge-to-edge windows and applies safe-drawing insets to the root
  UI, so headers and the finished screen stay clear of the status/navigation
  bars.
- Preparation and finished screens carry only control labels and run values;
  explanatory helper sentences, empty-state instructions, finish subtitles and
  preview placeholder text are omitted. Preview panes stay blank until a JPEG
  decodes.
- Two GPano-style output preview panes show the latest rendered JPEGs during
  processing and on the finished screen. Finished-screen previews are decoded
  before they are shown; if a preview cannot be loaded, its pane is omitted, and
  the whole preview section is hidden when none load.
- Per-file subprogress (decode → render → encode/write) is reported by the Rust
  core through JNI and folded into the single batch-level progress bar; there is
  no separate per-file bar, current-file label or keep-open reminder. Cancel is
  an X beside the bar, the previews use all remaining height, and an animated
  spinner indicates that the foreground batch is working.
- Output JPEGs embed an sRGB ICC profile and GPano XMP. Source XMP properties are
  retained, the GPano fields are replaced with the fixed output geometry, and the
  packet is normalized for Adobe XMPCore so viewers such as Aves and Google
  Photos recognize the panorama.
- Finished JPEGs are opened with the platform image viewer.
- The finished screen summarizes the rendering backend, core time and any GPU
  fallback. A Diagnostics dialog shows and copies a report with app/native
  versions, device/Android info, per-file backend, fallback reason, timing,
  dimensions, size, warnings and errors for the current foreground run.

## Build

The GitHub Actions workflow `.github/workflows/gpanor-android.yml` builds the
arm64-v8a Rust bridge with `cargo-ndk`, runs `gradle testDebugUnitTest` for the
JVM diagnostics helpers, builds the release APK with the AGP 8.7.3 / Kotlin 2.0.21
toolchain, signs it with the shared `personal-apps-android` keystore, and
verifies the APK package name, signature, and native library.

Local Android/Rust toolchains are not required for the normal workflow; the
APK is produced in CI. `GPANOR_KEYSTORE_FILE`, `GPANOR_KEYSTORE_PASSWORD`,
`GPANOR_KEY_ALIAS` and `GPANOR_KEY_PASSWORD` configure release signing.

## Layout

- `app/src/main/java/com/aio/gpanor/MainActivity.kt` — Compose screens, preview
  panes and the foreground batch coroutine
- `app/src/main/java/com/aio/gpanor/BatchRunner.kt` — direct seekable SAF input,
  staging fallback, native batch, preview discovery and output publishing
- `app/src/main/java/com/aio/gpanor/Diagnostics.kt` — metadata/report formatting
- `app/src/main/java/com/aio/gpanor/JsonExt.kt` — null-safe manifest readers
- `app/src/main/java/com/aio/gpanor/core/NativeCore.kt` — JNI declarations
- `app/src/test/java/com/aio/gpanor/DiagnosticsTest.kt` — diagnostics unit tests
- `../android-bridge` — Rust `cdylib` implementing those JNI calls

## Attribution and licences

GPanoR is licensed GPL-3.0-or-later (see `../LICENSE`). The shell's dark Compose
presentation and setup/processing/results flow follow the existing GPano Android
app, which is also GPL-3.0-or-later; no GPano Android runtime code is bundled.
The launcher icon is new artwork derived from the GPano icon with a stylized R.
Third-party notices are in `../THIRD_PARTY_NOTICES.md`.
