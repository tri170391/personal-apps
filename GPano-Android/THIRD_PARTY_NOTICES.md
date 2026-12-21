# GPano Android third-party notices

Original GPano Android source is licensed under **GPL-3.0-or-later**; see
[LICENSE](LICENSE).

This repository does not relicense the third-party components it builds with or
distributes. Their licenses remain in force.

## PRoot / pr-cli

GPano Android integrates the `:proot-engine` Android library from
[`oonid/pr`](https://github.com/oonid/pr), pinned at commit
`6224df78ca868a19a5867500f759ce95dd40016c` in
[`runtime/proot/engine.lock`](runtime/proot/engine.lock).

Upstream's multi-license map:

- `src/proot/` — GPL-2.0-or-later; built `libproot.so` includes talloc under
  LGPL-3.0-or-later and is GPL-3.0 as a whole
- `src/pr-cli/` — GPL-3.0-or-later (`libpr-cli.so`)
- `android/`, `scripts/`, `docs/` — MIT
- vendored dependencies retain their own licenses; see the upstream
  `vendor/` license files

The upstream multi-license file is included at
[`THIRD_PARTY_LICENSES/oonid-pr-LICENSE.txt`](THIRD_PARTY_LICENSES/oonid-pr-LICENSE.txt).
Copies of GPL-2.0, GPL-3.0, LGPL-3.0 and Apache-2.0 are in
[`THIRD_PARTY_LICENSES/`](THIRD_PARTY_LICENSES/).

## Android app dependencies

- AndroidX Compose, Activity, Lifecycle, DocumentFile, and Material3 —
  Apache-2.0
- Kotlin standard library and `kotlinx-coroutines-android` — Apache-2.0

## Debian runtime rootfs

The runtime rootfs is built from Debian Trixie packages including
`hugin-tools`, `enblend`, `libimage-exiftool-perl`, bash, coreutils, and their
shared-library dependencies. These packages retain their own licenses,
including GPL, LGPL, Artistic, BSD, and Apache licenses.

The rootfs keeps package copyright files under `/usr/share/doc/*/copyright` and
records the installed package/version list at
`/opt/aio-gpano/packages.manifest` inside the runtime. The build inputs are
[`runtime/rootfs/Dockerfile`](runtime/rootfs/Dockerfile) and
[`runtime/rootfs/build-rootfs.sh`](runtime/rootfs/build-rootfs.sh).

See [SOURCE_AVAILABILITY.md](SOURCE_AVAILABILITY.md) for the corresponding
source locations and source-offer obligations.
