#!/bin/bash
# Builds every Linux download of a release into dist/. Run it on Arch Linux, with
# cargo-generate-rpm installed (cargo install cargo-generate-rpm).
#
# All packages hold the same program, which runs on any x86-64 processor and needs
# only glibc 2.34, however new the system is that builds it.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."

name=materialboard
glibc=2.34
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
packager="Radioactiverm <76690913+Radioactiverm@users.noreply.github.com>"
page=https://github.com/Radioactiverm/MaterialBoard
about="MaterialBoard, built in Rust: a soundboard and voice changer"
export LC_ALL=C SOURCE_DATE_EPOCH
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -rf dist
mkdir -p dist

# ---- the program ----
unset CFLAGS CXXFLAGS LDFLAGS # no tuning for the processor of this computer
gcc -O2 -fno-builtin -Wall -c packaging/compat.c -o "$work/compat.o"
export CARGO_TARGET_DIR=$PWD/target/portable
export RUSTFLAGS="-C target-cpu=x86-64 -C link-arg=$PWD/target/portable/compat.o"
mkdir -p "$CARGO_TARGET_DIR"
cp "$work/compat.o" "$CARGO_TARGET_DIR/compat.o"
cargo test --release --locked --quiet
cargo build --release --locked --quiet
program=$CARGO_TARGET_DIR/release/$name

# Functions marked "w" are optional: the program starts without them.
newer=$(objdump -T "$program" | awk '$2 != "w"' | grep -oE 'GLIBC_[0-9.]+' | cut -d_ -f2 | sort -Vu | tail -1)
if [ "$(printf '%s\n' "$newer" "$glibc" | sort -V | tail -1)" != "$glibc" ]; then
    echo "The program needs glibc $newer, but should run with $glibc. Add the function to packaging/compat.c:" >&2
    objdump -T "$program" | grep -F "GLIBC_$newer" >&2
    exit 1
fi

PREFIX=/usr DESTDIR=$PWD/dist/tree ./install.sh
tree=$PWD/dist/tree

# ---- any distribution ----
folder=$name-$version-linux-x86_64
mkdir -p "$work/$folder/assets"
cp "$program" install.sh README.md LICENSE CHANGELOG.md "$work/$folder/"
cp assets/* "$work/$folder/assets/"
tar -C "$work" --owner=0 --group=0 --sort=name -czf "dist/$folder.tar.gz" "$folder"

# ---- Debian, Ubuntu, Mint ----
deb=$work/deb
mkdir -p "$deb/control"
cp -r "$tree" "$deb/data"
install -Dm644 LICENSE "$deb/data/usr/share/doc/$name/copyright"
cat > "$deb/control/control" <<C
Package: $name
Version: $version
Architecture: amd64
Section: sound
Priority: optional
Installed-Size: $(du -sk "$deb/data" | cut -f1)
Maintainer: $packager
Homepage: $page
Depends: libc6 (>= $glibc), libgcc-s1, libpipewire-0.3-0t64 | libpipewire-0.3-0, libfontconfig1, libwayland-client0, libwayland-egl1, libxkbcommon0, libegl1, libgl1, ffmpeg, pulseaudio-utils, pipewire-pulse
Recommends: xdg-desktop-portal
Description: Soundboard and voice changer built in Rust
 Adds a microphone that carries your voice and your sounds, for calls,
 games, recorders and browsers. Includes a boost, an equaliser and voice effects.
C
(cd "$deb/data" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$deb/control/md5sums"
echo 2.0 > "$deb/debian-binary"
for part in control data; do
    tar -C "$deb/$part" --owner=0 --group=0 --sort=name -cJf "$deb/$part.tar.xz" .
done
(cd "$deb" && ar rcD package.deb debian-binary control.tar.xz data.tar.xz)
cp "$deb/package.deb" "dist/${name}_${version}_amd64.deb"

# ---- Fedora, openSUSE ----
env -u CARGO_TARGET_DIR cargo generate-rpm --auto-req disabled --payload-compress zstd \
    --output "dist/$name-$version-1.x86_64.rpm"

# ---- Arch ----
mkdir "$work/arch"
{
    grep -E '^(depends|optdepends|license|url)=' packaging/arch/PKGBUILD
    cat <<P
pkgname=$name
pkgver=$version
pkgrel=1
pkgdesc="$about"
arch=(x86_64)
conflicts=($name-git)
options=(!strip !debug)
package() { cp -r "$tree/usr" "\$pkgdir/"; }
P
} > "$work/arch/PKGBUILD"
(cd "$work/arch" && PACKAGER=$packager PKGDEST=$PWD PKGEXT=.pkg.tar.zst makepkg --nodeps --noconfirm)
cp "$work/arch/$name-$version-1-x86_64.pkg.tar.zst" dist/

rm -rf dist/tree
(cd dist && sha256sum -- * > SHA256SUMS)
ls -lh dist
