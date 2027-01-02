# Licensing

Unless a file or third-party notice states otherwise, the original source in
this repository is licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE)
for the full license text.

| Project | License | Notes |
|---|---|---|
| `purehtml-ios/` | GPL-3.0-or-later | iOS WebKit viewer; no bundled third-party libraries |
| `purehtml-android/` | GPL-3.0-or-later | AndroidX/Kotlin dependencies are Apache-2.0; see its notices |
| `GPano-Android/` | GPL-3.0-or-later | Original code is GPL; bundled/runtime PRoot, pr-cli, and Debian rootfs components retain their own licenses |
| `GPano-Windows/` | GPL-3.0-or-later | Windows app source; Hugin and ExifTool are downloaded at runtime and retain their upstream licenses |
| `GPanoR/` | GPL-3.0-or-later | Android-first Rust-core GPano batch app; reuses GPano Android UI code under GPL; Rust crate, AndroidX/Compose, test-only JUnit/Hamcrest and third-party notices are present |

## Third-party components

- `purehtml-android/THIRD_PARTY_NOTICES.md` lists the Apache-2.0 AndroidX/Kotlin dependencies.
- `GPano-Android/THIRD_PARTY_NOTICES.md` lists the `oonid/pr` PRoot engine, `pr-cli`, and Debian rootfs components.
- `GPano-Android/SOURCE_AVAILABILITY.md` records the pinned upstream source and source-availability obligations.
- `GPano-Windows/THIRD_PARTY_NOTICES.md` and `GPano-Windows/SOURCE_AVAILABILITY.md` record the separately downloaded Hugin and ExifTool runtime components.

GPL allows redistribution and commercial distribution. It requires preserving
the license and making corresponding source available for GPL-covered work; it
does not prevent people from charging money for copies.

This repository does not provide legal advice. Third-party license terms
continue to apply to their respective components.
