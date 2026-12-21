The GPano release workflow writes runtime.json here. It identifies the versioned
Debian ARM64 rootfs archive published to the public DSH-artifacts Google Drive
folder. The APK does not contain the rootfs archive itself: the app downloads
the archive named by runtime.json on first launch or when the runtime SHA-256
changes, verifies its checksum, extracts it into app-private storage and
deletes the downloaded archive.

The workflow overwrites runtime.json in the build workspace with the real Drive
file ID, SHA-256 and size before running Gradle. This checked-in file is only a
placeholder for source builds. The rootfs-arm64.tar.gz.bin asset is generated
by the rootfs workflow and is removed before the APK is assembled, so it is not
packaged into the APK.
