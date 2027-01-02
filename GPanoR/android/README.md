# GPanoR Android shell

GPanoR is the successor to GPano Android. This shell is a new Kotlin/Compose app
(`com.aio.gpanor`) that uses the portable Rust GPanoR core shipped as
`libgpanor_android.so` inside the APK. It does not download a rootfs and does not
run PRoot, Hugin, or ExifTool.

## Behaviour

- Pick one or more TIFFs with the Android document picker, choose an output
  folder, and run the fixed v0 camera/lens profile.
- Copy TIFFs and finished JPEGs through app-private staging, so there are no
  broad storage permissions and no silent overwrites.
- A foreground `dataSync` service runs the batch and posts progress with a
  Cancel action. Leaving the app does not stop the batch.
- The active plan and per-file progress are persisted. If the process is
  recreated, the activity resumes the service and the core skips already
  completed outputs; the last finished batch is shown again on return.
- Finished JPEGs are opened with the platform image viewer.

## Build

The GitHub Actions workflow `.github/workflows/gpanor-android.yml` builds the
arm64-v8a Rust bridge with `cargo-ndk`, runs `gradle assembleRelease` with the
AGP 8.7.3 / Kotlin 2.0.21 toolchain, signs with the shared `personal-apps-android`
keystore, and verifies the APK package name, signature, and native library.

Local Android/Rust toolchains are not required for the normal workflow; the
APK is produced in CI. `GPANOR_KEYSTORE_FILE`, `GPANOR_KEYSTORE_PASSWORD`,
`GPANOR_KEY_ALIAS` and `GPANOR_KEY_PASSWORD` configure release signing.

## Layout

- `app/src/main/java/com/aio/gpanor/MainActivity.kt` — Compose screens
- `app/src/main/java/com/aio/gpanor/BatchService.kt` — foreground execution,
  notifications and persisted state transitions
- `app/src/main/java/com/aio/gpanor/BatchRunner.kt` — SAF staging, native batch,
  and publishing into the selected tree
- `app/src/main/java/com/aio/gpanor/BatchStore.kt` — atomic plan/state JSON
- `app/src/main/java/com/aio/gpanor/core/NativeCore.kt` — JNI declarations
- `../android-bridge` — Rust `cdylib` implementing those JNI calls

## Attribution and licences

GPanoR is licensed GPL-3.0-or-later (see `../LICENSE`). The shell's dark Compose
presentation and setup/processing/results flow follow the existing GPano Android
app, which is also GPL-3.0-or-later; no GPano Android runtime code is bundled.
The launcher icon is new artwork derived from the GPano icon with a stylized R.
Third-party notices are in `../THIRD_PARTY_NOTICES.md`.
