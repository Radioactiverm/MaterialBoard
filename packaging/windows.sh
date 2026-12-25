#!/bin/bash
# Builds the Windows downloads into dist/, on Linux: the program alone, and a zip. Needs cargo-xwin, clang, lld and llvm,
# and the target: rustup target add x86_64-pc-windows-msvc
#
# cargo-xwin downloads Microsoft's headers and libraries, under Microsoft's licence.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")/.."

name=materialboard
target=x86_64-pc-windows-msvc
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
folder=$name-$version-windows-x86_64

# With the C runtime inside, nobody has to install the Visual C++ package first.
# The other flags keep the folders of this computer out of the program's error messages.
export RUSTFLAGS="-C target-feature=+crt-static --remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=$name"
cargo xwin build --release --locked --target "$target"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/$folder" dist
cp "target/$target/release/$name.exe" LICENSE "$work/$folder/"
cp README.md "$work/$folder/README.txt"
cp "$work/$folder/$name.exe" "dist/$folder.exe"
rm -f "dist/$folder.zip"
bsdtar -C "$work" --uid 0 --gid 0 -acf "dist/$folder.zip" "$folder"
(cd dist && rm -f SHA256SUMS && sha256sum -- * > SHA256SUMS)
ls -lh "dist/$folder".*
