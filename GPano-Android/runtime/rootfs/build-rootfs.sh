#!/usr/bin/env bash
set -euo pipefail
FORCE="${1:-}"
HERE="$(cd -- "$(dirname -- "$0")" && pwd)"
PROJECT="$(cd -- "$HERE/../.." && pwd)"
IMAGE="aio-gpano-rootfs:trixie-arm64"
OUT="$PROJECT/app/src/main/assets/runtime/rootfs-arm64.tar.gz.bin"
MANIFEST="$OUT.manifest"

command -v docker >/dev/null || { echo '[ERROR] Docker CLI is unavailable in this build environment.' >&2; exit 1; }

fingerprint() {
  (cd "$HERE" && sha256sum Dockerfile template.pto smoke-test.sh build-rootfs.sh) | sha256sum | awk '{print $1}'
}
INPUT_HASH="$(fingerprint)"
if [[ "$FORCE" != "--force" && -s "$OUT" && -s "$OUT.sha256" && -s "$MANIFEST" ]] \
   && grep -qx "input_sha256=$INPUT_HASH" "$MANIFEST" \
   && (cd "$(dirname "$OUT")" && sha256sum -c "$(basename "$OUT").sha256" >/dev/null); then
  echo "[SKIP] Existing Debian rootfs is current and checksum-valid: $OUT"
  exit 0
fi

# All source context, container export and compression work happen inside a
# disposable Linux workspace. Only the final rootfs archive and its metadata
# are copied back into the project.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/aio-gpano-rootfs.XXXXXX")"
CONTAINER_ID=""
cleanup() {
  local status=$?
  trap - EXIT
  if [[ -n "${CONTAINER_ID:-}" ]]; then docker rm -f "$CONTAINER_ID" >/dev/null 2>&1 || true; fi
  if [[ -n "${WORK:-}" && -d "$WORK" ]]; then
    echo "[ROOTFS] Removing temporary build workspace: $WORK"
    rm -rf -- "$WORK"
  fi
  exit "$status"
}
trap cleanup EXIT INT TERM
CONTEXT="$WORK/context"
mkdir -p "$CONTEXT"
cp "$HERE/Dockerfile" "$HERE/template.pto" "$HERE/smoke-test.sh" "$CONTEXT/"

echo '[ROOTFS] Building Debian Trixie ARM64 image from a temporary build workspace…'
docker buildx build --platform linux/arm64 --load -t "$IMAGE" "$CONTEXT"

echo '[ROOTFS] Running runtime smoke test…'
docker run --rm --platform linux/arm64 "$IMAGE" /opt/aio-gpano/smoke-test.sh

echo '[ROOTFS] Running hugin_executor functional test…'
docker run --rm --platform linux/arm64 \
  -v "$HERE/test:/test:ro" \
  "$IMAGE" /test/functional-test.sh

CONTAINER_ID="$(docker create --platform linux/arm64 "$IMAGE")"
docker export "$CONTAINER_ID" -o "$WORK/rootfs-docker-export.tar"
docker rm -f "$CONTAINER_ID" >/dev/null 2>&1 || true
CONTAINER_ID=""

# Android's untrusted-app SELinux policy forbids creating hard links, even
# inside the app's private data directory. Docker export preserves Debian's
# hard-linked files as tar hard-link entries; Android toybox tar then fails
# with EACCES while extracting them. Extract on Linux (where hard links work),
# then repack with GNU tar --hard-dereference so each link becomes an
# independent regular file. Symbolic links are deliberately preserved.
mkdir -p "$WORK/rootfs"
tar -xf "$WORK/rootfs-docker-export.tar" -C "$WORK/rootfs"
tar --hard-dereference -C "$WORK/rootfs" -cf "$WORK/rootfs-android.tar" .

# Assert the Android-bound archive has no hard-link entries, while keeping
# symlinks intact. GNU tar verbose type markers: h = hard link, l = symlink.
if tar -tvf "$WORK/rootfs-android.tar" | awk '$1 ~ /^h/ { found=1 } END { exit !found }'; then
  echo '[ERROR] Hard-link entries remain in Android rootfs archive.' >&2
  exit 1
fi
if ! tar -tvf "$WORK/rootfs-android.tar" | awk '$1 ~ /^l/ { found=1 } END { exit found ? 0 : 1 }'; then
  echo '[ERROR] Expected Debian symbolic links were not preserved.' >&2
  exit 1
fi
gzip -6 -n -c "$WORK/rootfs-android.tar" > "$WORK/rootfs-arm64.tar.gz"

mkdir -p "$(dirname "$OUT")"
install -m 0644 "$WORK/rootfs-arm64.tar.gz" "$OUT.tmp"
mv -f "$OUT.tmp" "$OUT"
(cd "$(dirname "$OUT")" && sha256sum "$(basename "$OUT")" > "$(basename "$OUT").sha256.tmp")
mv -f "$OUT.sha256.tmp" "$OUT.sha256"
{
  echo "input_sha256=$INPUT_HASH"
  echo "image=$IMAGE"
  echo "platform=linux/arm64"
  echo "created_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "archive_sha256=$(sha256sum "$OUT" | awk '{print $1}')"
} > "$MANIFEST.tmp"
mv -f "$MANIFEST.tmp" "$MANIFEST"
printf '\n[OK] Rootfs artifact: %s\n' "$OUT"
du -h "$OUT"
