#!/usr/bin/env bash
set -euo pipefail
FORCE="${1:-}"
HERE="$(cd -- "$(dirname -- "$0")" && pwd)"
PROJECT="$(cd -- "$HERE/../.." && pwd)"
LOCK="$HERE/engine.lock"
REPO="https://github.com/oonid/pr.git"
REF="${AIO_PROOT_ENGINE_REF:-main}"
MODULE_OUT="$PROJECT/vendor/oonid-pr/android/proot-engine"
JNI_REL="src/main/jniLibs/arm64-v8a"
MANIFEST="$HERE/engine-build-manifest.txt"

if [[ -f "$HOME/.cargo/env" ]]; then
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
elif [[ -d "$HOME/.cargo/bin" ]]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi
for tool in git python3 make curl unzip sha256sum readelf file cargo rustc rustup; do
  command -v "$tool" >/dev/null 2>&1 || { echo "[ERROR] Missing WSL2 build tool: $tool" >&2; exit 1; }
done

LOCKED="$(sed -n 's/^commit=//p' "$LOCK" 2>/dev/null | head -n1 || true)"
RECIPE_HASH="$(sha256sum "$HERE/build-proot-engine.sh" "$HERE/patch-upstream-engine.py" | sha256sum | awk '{print $1}')"
if [[ "$FORCE" != "--force" && -n "$LOCKED" && -s "$MANIFEST" \
   && -s "$MODULE_OUT/$JNI_REL/libproot.so" \
   && -s "$MODULE_OUT/$JNI_REL/libproot-loader.so" \
   && -s "$MODULE_OUT/$JNI_REL/libpr-cli.so" ]] \
   && grep -qx "oonid/pr commit: $LOCKED" "$MANIFEST" \
   && grep -qx "recipe sha256: $RECIPE_HASH" "$MANIFEST" \
   && (cd "$MODULE_OUT/$JNI_REL" && sha256sum -c "$MANIFEST.sha256" >/dev/null 2>&1); then
  echo "[SKIP] Existing Android PRoot integration artifacts are current and checksum-valid ($LOCKED)."
  exit 0
fi

# Keep the complete upstream clone, all recursive submodules, NDK, and compiler
# intermediates in a unique Linux-side temporary workspace. The project only
# receives the upstream Android Gradle module (required by settings.gradle.kts)
# plus the three built native payloads and small provenance/checksum manifests.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/aio-gpano-proot.XXXXXX")"
cleanup() {
  local status=$?
  trap - EXIT
  if [[ -n "${WORK:-}" && -d "$WORK" ]]; then
    echo "[ENGINE] Removing temporary build workspace: $WORK"
    rm -rf -- "$WORK"
  fi
  exit "$status"
}
trap cleanup EXIT INT TERM
VENDOR="$WORK/oonid-pr"

if [[ -n "$LOCKED" ]]; then
  echo "[ENGINE] Shallow-cloning pinned oonid/pr commit $LOCKED…"
  git init "$VENDOR"
  git -C "$VENDOR" remote add origin "$REPO"
  git -C "$VENDOR" fetch --depth 1 --filter=blob:none origin "$LOCKED"
  git -C "$VENDOR" checkout --detach FETCH_HEAD
else
  echo "[ENGINE] Shallow-cloning oonid/pr ref $REF…"
  git clone --depth 1 --filter=blob:none --no-checkout "$REPO" "$VENDOR"
  git -C "$VENDOR" fetch --depth 1 --filter=blob:none origin "$REF"
  git -C "$VENDOR" checkout --detach FETCH_HEAD
fi

# Convert public GitHub SSH submodule URLs to HTTPS; no SSH key/token needed.
ensure_git_url_rewrite() {
  local target="$1"
  local instead_of="$2"
  git config --global --add url."$target".insteadOf "$instead_of" 2>/dev/null || true
}
ensure_git_url_rewrite 'https://github.com/' 'git@github.com:'
ensure_git_url_rewrite 'https://github.com/' 'ssh://git@github.com/'
ensure_git_url_rewrite 'https://github.com/' 'git://github.com/'

# The upstream musl submodule URL is not consistently reachable from hosted CI
# runners. Use a mirror only in CI; the submodule commit remains pinned by the
# parent repository, so Git still verifies the exact required tree.
if [[ "${CI:-}" == "true" ]]; then
  ensure_git_url_rewrite 'https://github.com/ifduyue/musl.git' 'https://git.musl-libc.org/git/musl'
fi

echo '[ENGINE] Fetching recursive submodules shallowly (4 jobs)…'
git -C "$VENDOR" submodule sync --recursive
git -C "$VENDOR" -c protocol.version=2 submodule update --init --recursive --depth 1 --jobs 4
COMMIT="$(git -C "$VENDOR" rev-parse HEAD)"
if [[ -z "$LOCKED" ]]; then
  { grep -v '^commit=' "$LOCK" 2>/dev/null || true; echo "commit=$COMMIT"; } > "$LOCK.tmp"
  mv "$LOCK.tmp" "$LOCK"
  echo "[ENGINE] Pinned resolved commit in project lock: $COMMIT"
elif [[ "$COMMIT" != "$LOCKED" ]]; then
  echo "[ERROR] Checked-out engine commit $COMMIT differs from lock $LOCKED" >&2
  exit 1
fi

python3 "$HERE/patch-upstream-engine.py" "$VENDOR/android/proot-engine/build.gradle.kts"

# The upstream build downloads NDK r27c. Keep its archive, extraction and all
# intermediate outputs inside this same disposable Linux workspace.
export PROOT_NDK_DIR="$WORK/ndk"
mkdir -p "$PROOT_NDK_DIR"
echo "[ENGINE] Temporary build workspace: $WORK"
(
  cd "$VENDOR"
  bash scripts/build.sh --arch=arm64
  rustup target add aarch64-linux-android >/dev/null

  # build.sh honors PROOT_NDK_DIR and extracts NDK r27c into the temporary
  # workspace. build-pr-cli.sh currently expects the same NDK under the
  # repository's build/ndk path, so provide a temporary symlink there. Both
  # the target and link live inside WORK and disappear with the workspace.
  NDK_ROOT="$PROOT_NDK_DIR/android-ndk-r27c"
  if [[ ! -d "$NDK_ROOT" ]]; then
    echo "[ERROR] NDK r27c was not extracted at expected temporary path: $NDK_ROOT" >&2
    exit 1
  fi
  mkdir -p build/ndk
  ln -sfn "$NDK_ROOT" build/ndk/android-ndk-r27c
  echo "[ENGINE] Linking temporary NDK into upstream CLI build's expected path…"
  bash scripts/build-pr-cli.sh
)

# Copy only the Android Gradle module needed by the Windows Gradle build.
# Native outputs are inserted into its jniLibs directory; no Git checkout,
# submodule working trees, NDK, or compiler intermediates leave /tmp.
mkdir -p "$(dirname "$MODULE_OUT")"
rm -rf "$MODULE_OUT.tmp"
cp -a "$VENDOR/android/proot-engine" "$MODULE_OUT.tmp"
mkdir -p "$MODULE_OUT.tmp/$JNI_REL"
install -m 0755 "$VENDOR/build/out/arm64/proot" "$MODULE_OUT.tmp/$JNI_REL/libproot.so"
install -m 0755 "$VENDOR/build/out/arm64/loader" "$MODULE_OUT.tmp/$JNI_REL/libproot-loader.so"
for candidate in \
  "$VENDOR/android/proot-engine/$JNI_REL/libpr-cli.so" \
  "$VENDOR/build/out/arm64/libpr-cli.so" \
  "$VENDOR/build/out/arm64/pr-cli"; do
  if [[ -s "$candidate" ]]; then
    install -m 0755 "$candidate" "$MODULE_OUT.tmp/$JNI_REL/libpr-cli.so"
    break
  fi
done
for name in libproot.so libproot-loader.so libpr-cli.so; do
  [[ -s "$MODULE_OUT.tmp/$JNI_REL/$name" ]] || { echo "[ERROR] Missing engine payload after build: $name" >&2; exit 1; }
done

# Write provenance inside the module so the integration can be packaged and
# verified without retaining the full upstream Git repository.
{
  echo "oonid/pr commit: $COMMIT"
  echo "recipe sha256: $RECIPE_HASH"
  echo 'target ABI: arm64-v8a'
  echo 'NDK: r27c (upstream pinned SHA-256)'
  echo 'Build workspace: temporary WSL /tmp (removed after build)'
  (cd "$MODULE_OUT.tmp/$JNI_REL" && sha256sum libproot.so libproot-loader.so libpr-cli.so)
} > "$MODULE_OUT.tmp/aio-build-manifest.txt"
(cd "$MODULE_OUT.tmp/$JNI_REL" && sha256sum libproot.so libproot-loader.so libpr-cli.so > "$MODULE_OUT.tmp/aio-build-manifest.sha256")
rm -rf "$MODULE_OUT"
mv "$MODULE_OUT.tmp" "$MODULE_OUT"
cp "$MODULE_OUT/aio-build-manifest.txt" "$MANIFEST"
cp "$MODULE_OUT/aio-build-manifest.sha256" "$MANIFEST.sha256"
echo "[OK] Android PRoot Gradle module and native artifacts staged: $MODULE_OUT"
