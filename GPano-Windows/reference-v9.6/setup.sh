#!/usr/bin/env bash
set -euo pipefail

# Colourise installer messages only when writing to an interactive terminal.
# Respect NO_COLOR (https://no-color.org/) and TERM=dumb.
if [[ -t 1 && -z "${NO_COLOR:-}" && "${TERM:-dumb}" != "dumb" ]]; then
    C_RESET=$'\033[0m'
    C_BLUE=$'\033[1;34m'
    C_GREEN=$'\033[1;32m'
    C_YELLOW=$'\033[1;33m'
    C_RED=$'\033[1;31m'
else
    C_RESET=''
    C_BLUE=''
    C_GREEN=''
    C_YELLOW=''
    C_RED=''
fi
info()    { printf '%s[INFO]%s %s\n' "$C_BLUE" "$C_RESET" "$*"; }
success() { printf '%s[ OK ]%s %s\n' "$C_GREEN" "$C_RESET" "$*"; }
notice()  { printf '%s[NOTE]%s %s\n' "$C_YELLOW" "$C_RESET" "$*"; }
error()   { printf '%s[ERROR]%s %s\n' "$C_RED" "$C_RESET" "$*" >&2; }

SUDO=()
if [[ "${EUID:-$(id -u)}" -ne 0 ]]; then
    if command -v sudo >/dev/null 2>&1; then
        SUDO=(sudo)
    else
        error "Not running as root and 'sudo' is not installed."
        exit 1
    fi
fi

info "Updating package lists..."
"${SUDO[@]}" apt-get update

info "Installing dependencies..."
DEBIAN_FRONTEND=noninteractive "${SUDO[@]}" apt-get install -y --no-install-recommends \
    hugin-tools \
    libimage-exiftool-perl \
    libvips-tools \
    ncurses-bin \
    util-linux \
    ca-certificates \
    curl \
    tar

# Remove Ubuntu's apt-managed Chafa so there is only one implementation in PATH.
# This is intentional: the project standardises on upstream Chafa 1.18.3+.
# WSL2 is Linux amd64 (not native Windows): use upstream's prebuilt Linux
# archive there. Ubuntu under Termux/proot is arm64: build from source only
# when needed.
CHAFA_TARGET_VERSION="1.18.3"
if dpkg-query -W -f='${Status}' chafa 2>/dev/null | grep -q '^install ok installed$'; then
    notice "Removing Ubuntu's apt-managed Chafa to avoid PATH/version conflicts..."
    DEBIAN_FRONTEND=noninteractive "${SUDO[@]}" apt-get purge -y chafa
fi
current_chafa_version=""
if command -v chafa >/dev/null 2>&1; then
    current_chafa_version="$(chafa --version 2>/dev/null | sed -nE 's/.*version ([0-9]+\.[0-9]+\.[0-9]+).*/\1/p' | head -n 1 || true)"
fi
version_is_sufficient() {
    [[ -n "$1" ]] && [[ "$(printf '%s\n%s\n' "$CHAFA_TARGET_VERSION" "$1" | sort -V | head -n 1)" == "$CHAFA_TARGET_VERSION" ]]
}

if version_is_sufficient "$current_chafa_version"; then
    success "Chafa ${current_chafa_version} already meets the ${CHAFA_TARGET_VERSION} minimum."
else
    machine="$(dpkg --print-architecture)"
    build_dir="$(mktemp -d)"
    cleanup_build() { rm -rf "$build_dir"; }
    trap cleanup_build EXIT

    case "$machine" in
        amd64)
            info "Installing upstream Chafa ${CHAFA_TARGET_VERSION} Linux x86_64 binary..."
            archive="chafa-${CHAFA_TARGET_VERSION}-1-x86_64-linux-gnu.tar.gz"
            curl -fL --retry 3 \
                "https://hpjansson.org/chafa/releases/static/${archive}" \
                -o "$build_dir/chafa.tar.gz"
            # Extract the complete upstream archive: its internal layout may
            # include a versioned directory, so do not assume a particular path.
            tar -xzf "$build_dir/chafa.tar.gz" -C "$build_dir"
            binary_path="$(find "$build_dir" -type f -name chafa -perm /111 -print -quit)"
            if [[ -z "$binary_path" ]]; then
                error "Upstream archive did not contain an executable named 'chafa'."
                notice "Archive contents (first 40 entries):" >&2
                tar -tzf "$build_dir/chafa.tar.gz" | sed -n '1,40p' >&2
                exit 1
            fi
            "${SUDO[@]}" install -m 0755 "$binary_path" /usr/local/bin/chafa
            ;;
        arm64)
            info "Building upstream Chafa ${CHAFA_TARGET_VERSION} once for ARM64..."
            # Chafa's official release-tarball build requires a C compiler,
            # make, GLib development files and (for the CLI) FreeType headers.
            # pkg-config is used by configure to locate the development libs.
            DEBIAN_FRONTEND=noninteractive "${SUDO[@]}" apt-get install -y --no-install-recommends \
                build-essential pkg-config libglib2.0-dev libfreetype6-dev
            for tool in gcc make pkg-config; do
                if ! command -v "$tool" >/dev/null 2>&1; then
                    error "Required Chafa build tool '$tool' is still unavailable after installing build dependencies."
                    exit 1
                fi
            done
            for module in glib-2.0 freetype2; do
                if ! pkg-config --exists "$module"; then
                    error "Required Chafa development dependency '$module' was not found by pkg-config."
                    exit 1
                fi
            done
            curl -fL --retry 3 \
                "https://hpjansson.org/chafa/releases/chafa-${CHAFA_TARGET_VERSION}.tar.xz" \
                -o "$build_dir/chafa.tar.xz"
            tar -xJf "$build_dir/chafa.tar.xz" -C "$build_dir"
            (
                cd "$build_dir/chafa-${CHAFA_TARGET_VERSION}"
                ./configure --prefix=/usr/local --disable-static
                make -j2
                "${SUDO[@]}" make install
            )
            "${SUDO[@]}" ldconfig
            ;;
        *)
            error "Unsupported architecture for the Chafa binary installer: ${machine}."
            notice "Install Chafa ${CHAFA_TARGET_VERSION}+ manually for this architecture." >&2
            exit 1
            ;;
    esac

    hash -r
    installed_chafa_version="$(chafa --version 2>/dev/null | sed -nE 's/.*version ([0-9]+\.[0-9]+\.[0-9]+).*/\1/p' | head -n 1)"
    if ! version_is_sufficient "$installed_chafa_version"; then
        error "Expected Chafa ${CHAFA_TARGET_VERSION} or newer, found ${installed_chafa_version:-unknown}."
        exit 1
    fi
    trap - EXIT
    cleanup_build
fi

mkdir -p in out
chmod +x remap_tui.sh

printf '\n'
success "Setup complete!"
printf '  %sHugin:%s    %s\n' "$C_GREEN" "$C_RESET" "$(command -v hugin_executor)"
printf '  %sExifTool:%s %s\n' "$C_GREEN" "$C_RESET" "$(exiftool -ver)"
printf '  %sChafa:%s    %s (%s)\n' "$C_GREEN" "$C_RESET" "$(command -v chafa)" "$(chafa --version | head -n 1)"
printf '  %sVips:%s     %s\n' "$C_GREEN" "$C_RESET" "$(command -v vipsthumbnail || printf 'not installed')"
printf '  %sVips:%s     %s\n' "$C_GREEN" "$C_RESET" "$(vips --version 2>/dev/null || printf 'not installed')"
printf '  %sFlock:%s    %s\n' "$C_GREEN" "$C_RESET" "$(command -v flock)"
