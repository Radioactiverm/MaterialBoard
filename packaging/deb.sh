#!/bin/bash
# Builds a .deb for Ubuntu 24.04, Debian 13 and newer into the folder dist/.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
tree=$(mktemp -d)
trap 'rm -rf "$tree"' EXIT
chmod 755 "$tree"

PREFIX=/usr DESTDIR=$tree ./install.sh
strip "$tree/usr/bin/materialboard"
install -Dm644 LICENSE "$tree/usr/share/doc/materialboard/copyright"
mkdir -p "$tree/DEBIAN" dist
cat > "$tree/DEBIAN/control" <<C
Package: materialboard
Version: $version
Architecture: $arch
Section: sound
Priority: optional
Maintainer: Radioactiverm <76690913+Radioactiverm@users.noreply.github.com>
Homepage: https://github.com/Radioactiverm/MaterialBoard
Depends: libc6 (>= 2.39), libgcc-s1, libpipewire-0.3-0t64, libfontconfig1, libwayland-client0, libxkbcommon0, libegl1, libgl1, ffmpeg, pulseaudio-utils, pipewire-pulse
Recommends: xdg-desktop-portal
Description: Soundboard and voice changer with its own virtual microphone
 Adds a microphone that carries your voice and your sounds, for calls,
 games, recorders and browsers. Includes a boost, an equaliser and voice effects.
C
dpkg-deb --root-owner-group --build "$tree" "dist/materialboard_${version}_$arch.deb"
