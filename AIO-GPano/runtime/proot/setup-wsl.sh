#!/usr/bin/env bash
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive

if ! command -v apt-get >/dev/null 2>&1; then
  echo '[ERROR] This setup script expects an Ubuntu/Debian WSL distribution with apt-get.' >&2
  exit 1
fi

echo '[WSL SETUP] Installing/checking native build prerequisites…'
sudo apt-get update
sudo apt-get install -y \
  build-essential git python3 make curl unzip file binutils \
  pkg-config cmake clang lld libssl-dev ca-certificates

# Install Rust using the official rustup installer when Cargo is absent.
# Ubuntu's distro Cargo package may lag the toolchain required by upstream.
if ! command -v cargo >/dev/null 2>&1 || ! command -v rustup >/dev/null 2>&1; then
  echo '[WSL SETUP] Installing Rust stable via rustup…'
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
fi

# rustup normally updates the invoking shell profile, but this non-interactive
# build must explicitly load Cargo's environment in the current process.
if [[ -f "$HOME/.cargo/env" ]]; then
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
fi

if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1 || ! command -v rustup >/dev/null 2>&1; then
  echo '[ERROR] Rust installation did not expose cargo, rustc and rustup in PATH.' >&2
  echo 'Close and reopen WSL, then run 00_setup_wsl.bat again.' >&2
  exit 1
fi

rustup toolchain install stable --profile minimal
rustup default stable
rustup target add aarch64-linux-android

echo "[OK] WSL build prerequisites ready. Cargo: $(cargo --version)"
echo '[NOTE] This step does not install or modify Docker. The Debian rootfs build still requires a working Docker Buildx engine.'
