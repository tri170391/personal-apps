# GPano Android source availability

GPano Android's original source is in this repository under GPL-3.0-or-later. The
following third-party components must also be accounted for when distributing
the APK or runtime archive.

## PRoot engine and pr-cli

- Upstream: <https://github.com/oonid/pr>
- Pinned commit: `6224df78ca868a19a5867500f759ce95dd40016c`
- Lock file: [`runtime/proot/engine.lock`](runtime/proot/engine.lock)
- Build inputs: [`runtime/proot/build-proot-engine.sh`](runtime/proot/build-proot-engine.sh)
  and [`runtime/proot/patch-upstream-engine.py`](runtime/proot/patch-upstream-engine.py)

The CI build checks out that exact upstream commit and its recursive
submodules, applies the small Gradle compatibility patch, and builds the
native payloads. The full upstream checkout is temporary; the pinned commit,
build scripts, and patch are the reproducible source path for the distributed
PRoot/pr-cli binaries.

## Debian rootfs

- Base: Debian Trixie ARM64 (`debian:trixie-slim`)
- Build inputs: [`runtime/rootfs/Dockerfile`](runtime/rootfs/Dockerfile),
  [`runtime/rootfs/build-rootfs.sh`](runtime/rootfs/build-rootfs.sh), and
  [`runtime/rootfs/template.pto`](runtime/rootfs/template.pto)
- Exact installed package/version manifest: `/opt/aio-gpano/packages.manifest`
  inside the built rootfs
- Copyright files: retained inside the rootfs at `/usr/share/doc/*/copyright`

Corresponding Debian source packages are available from the Debian archive and
<https://sources.debian.org/> for the versions recorded in the package
manifest.

## Distribution obligation

When distributing GPL/LGPL-covered binaries, retain the applicable notices and
make the corresponding source available as required by those licenses. Do not
represent the bundled third-party components as GPL-3.0-only or as MIT simply
because GPano Android's original source is GPL-3.0-or-later.
