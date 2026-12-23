# PureHTML for Android

Android counterpart of the iOS PureHTML app: a lightweight, full-screen WebView for
single-file interactive HTML artifacts (inline JS, Canvas/WebGL, Web Audio, external CDNs).

## Features

- Open `.html` files via the system document picker, or "Open with" / share from other apps.
- Welcome screen with app icon, tagline, version, and a validated **Recent** list.
- Hidden-by-default floating toolbar: close, open file, zoom −5%, zoom readout, zoom +5%, hide.
- Toolbar collapses on downward scroll; never auto-opens on upward scroll.
- Zoom is applied as injected CSS (`html { zoom: … }`) and persisted (default 75%).
- Edge-to-edge layout with status-bar / navigation-bar / cutout insets accounted for.

## Layout

| Path | Purpose |
|---|---|
| `app/src/main/java/com/local/purehtml/MainActivity.kt` | All UI, WebView setup, file intents, toolbar, zoom |
| `app/src/main/java/com/local/purehtml/RecentFilesStore.kt` | Recent files persisted in SharedPreferences with persisted SAF URI permissions |
| `icon_tool.py` | Generates legacy and adaptive launcher icons with Pillow (run in CI) |
| `app/build.gradle.kts` | App config; release build is signed from CI-provided environment variables |
| `.github/workflows/purehtml-android-build.yml` | CI: JDK 17 + Android SDK 35 + Gradle 8.9, builds and verifies `app-release.apk` |

## Build

Push changes under `purehtml-android/` (or run the workflow manually). The
`PureHTML-Android-APK` artifact contains `app-release.apk`, installable by sideloading.

## Release signing

The release APK reuses the repository's shared Android signing identity; no key is
stored in the repository. The workflow reads these repository secrets (the `GPANO_*`
equivalents are also accepted):

- `ANDROID_KEYSTORE_BASE64` — base64-encoded keystore
- `ANDROID_KEYSTORE_PASSWORD`
- `ANDROID_KEY_ALIAS`
- `ANDROID_KEY_PASSWORD`

It decodes the keystore into `$RUNNER_TEMP`, maps it to the `PUREHTML_KEY*`
environment variables consumed by Gradle, fails before building if any secret is
missing, and runs `apksigner verify` on the result. Builds signed with this key can
only update installations that were signed with the same key; the earlier build signed
with the removed `purehtml-release.p12` must be uninstalled once.

## Permissions and web APIs

- **Geolocation is enabled:** the manifest requests `ACCESS_FINE_LOCATION` and
  `ACCESS_COARSE_LOCATION`; `WebChromeClient.onGeolocationPermissionsShowPrompt`
  handles the WebView request, and the app asks for the Android runtime permission
  when a page first calls `navigator.geolocation`. Content-URI pages are loaded with a
  `file:///android_asset/` base URL so they get a potentially trustworthy origin
  (secure-context APIs such as geolocation can run).
- The WebView base background is black, and a full-screen black loading screen with an
  indeterminate spinner is shown while a page loads.
- Other privileged web APIs (camera/mic, file inputs, motion/orientation,
  notifications) are not wired up yet.

## Web storage and cookies

The app uses the system Android WebView (the same engine as Chrome, provided by the
Android System WebView / Chrome package). Cookies, HTTP cache, DOM storage and
IndexedDB are kept in the app's persistent WebView profile (`CookieManager` cookies,
`LOAD_DEFAULT` cache mode), including third-party and `file://` cookies; cookies are
flushed to disk on page finish and on pause. Nothing clears the WebView data on file
close. As on iOS this profile is app-private and not shared with Chrome.

## Notes / known limitations

- Content URIs (from SAF, "Open with", or share) don't expose a parent directory, so
  relative resource URLs inside the HTML may not resolve. Absolute CDN URLs work.
  `file://` URIs do get their parent directory as the base URL.
- Recent entries use persisted SAF URI permissions; files opened through share intents
  may not grant persistable permissions, so those entries are validated and pruned on
  next start if the app can no longer read them.

## License

Original PureHTML Android source is licensed under **GPL-3.0-or-later**. See
[LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
