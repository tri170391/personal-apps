# PureHTML for iOS

A lightweight full-screen WebKit viewer for single-file interactive HTML artifacts
(inline JS, Canvas/WebGL, Web Audio, and external CDNs such as Tailwind, React, or
Three.js).

## Files

| File | Purpose |
|---|---|
| `PureHTMLApp.swift` | SwiftUI app lifecycle, file picker, URL handler, top status-bar vignette, floating Liquid Glass toolbar |
| `WebView.swift` | `WKWebView` wrapper: CSS `zoom` injection, scroll-to-hide, viewport fallback, Liquid Glass modifiers |
| `RecentFiles.swift` | Recent-file store: security-scoped bookmarks persisted in `UserDefaults`, startup/open validation and pruning |
| `project.yml` | XcodeGen spec (generates `Generated-Info.plist`, so no manual Info.plist is needed) |
| `.github/workflows/purehtml-build.yml` | Cloud build: generates the app icon with Pillow, runs XcodeGen, builds unsigned `.ipa`, uploads artifact |

## Build

Pushes touching `purehtml-ios/` trigger the `Build PureHTML iOS IPA` workflow. Download the
`PureHTML-iOS-IPA` artifact from the run and sideload `PureHTML-iOS.ipa` (e.g. via SideStore).
Uninstall the previous `com.local.purehtml` app before installing a new build so iOS
clears cached screen-size flags.

## Behavior notes

- Controls are hidden on launch; tap the bottom-right circular button to reveal the
  floating pill (close, open file, zoom −5%, zoom readout, zoom +5%, hide).
- Zoom is applied as injected CSS (`html { zoom: … }`) rather than `WKWebView.pageZoom`,
  and persisted in `UserDefaults` under `savedPageZoom` (default 75%).
- HTML is read into a string while the security-scoped resource is open and rendered
  with `loadHTMLString(_:baseURL:)`, which avoids the sandbox race with `loadFileURL`.
- Cookies, HTTP cache and web storage use the system WKWebView default on-disk
  `WKWebsiteDataStore` and survive app restarts (kept inside the app sandbox, separate
  from Safari).
- **Geolocation:** pages can call `navigator.geolocation`; the app declares
  `NSLocationWhenInUseUsageDescription` and the system WKWebView shows the location
  permission prompt. Other privileged web APIs (camera/mic, file inputs, motion,
  notifications) are not enabled yet.
- A full-screen black loading screen with a spinner is shown while a file is being opened
  from a storage provider (starting when the picker opens) and while the page is loading;
  the WebView base background is black. Provider files are read with `NSFileCoordinator`
  coordinated reads and retried briefly, covering the File Provider registration/download
  window (including local "On My iPhone" files managed by `fileproviderd`).

## License

Original PureHTML source is licensed under **GPL-3.0-or-later**. See
[LICENSE](LICENSE).
