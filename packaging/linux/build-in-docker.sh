#!/bin/bash
# Builds the Linux packages inside Docker (works from macOS with Colima/Docker Desktop).
#   packaging/linux/build-in-docker.sh appimage|flatpak [linux/amd64|linux/arm64]
# Without a platform the host architecture is used (arm64 on Apple Silicon).
set -eo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WHAT="${1:?usage: $0 appimage|flatpak [platform]}"
PLATFORM="${2:-}"
PLAT_ARGS=()
[ -n "$PLATFORM" ] && PLAT_ARGS=(--platform "$PLATFORM")
TAG="$(echo "${PLATFORM:-native}" | tr '/' '-')"

case "$WHAT" in
appimage)
    docker run --rm "${PLAT_ARGS[@]}" -v "$ROOT:/src" -w /src \
        -e CARGO_TARGET_DIR="/src/target/docker-$TAG" \
        debian:trixie bash -euc '
            apt-get update -qq
            DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
                build-essential ca-certificates curl file pkg-config \
                libgtk-4-dev libadwaita-1-dev librsvg2-bin librsvg2-common libglib2.0-bin >/dev/null
            curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
            . "$HOME/.cargo/env"
            ./packaging/appimage/build-appimage.sh'
    ;;
flatpak)
    docker run --rm --privileged "${PLAT_ARGS[@]}" -v "$ROOT:/src" -w /src \
        fedora:latest bash -euc '
            dnf install -y -q flatpak flatpak-builder git >/dev/null
            flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
            flatpak-builder --install-deps-from=flathub --force-clean --disable-rofiles-fuse \
                --repo=/tmp/repo /tmp/build-dir packaging/flatpak/com.mancorporation.Chess.yml
            mkdir -p dist
            flatpak build-bundle /tmp/repo "dist/Chess-$(uname -m).flatpak" com.mancorporation.Chess
            echo "==> Done: dist/Chess-$(uname -m).flatpak"'
    ;;
*) echo "unknown target $WHAT" >&2; exit 1 ;;
esac
