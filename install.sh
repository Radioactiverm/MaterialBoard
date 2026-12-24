#!/bin/bash
# Builds MaterialBoard and installs it for the current user only (no root needed).
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
cargo test --release --quiet
cargo build --release --quiet
bin=$HOME/.local/bin/materialboard
data=${XDG_DATA_HOME:-$HOME/.local/share}
install -Dm755 target/release/materialboard "$bin"
install -Dm644 assets/net.local.materialboard.svg "$data/icons/hicolor/scalable/apps/net.local.materialboard.svg"
mkdir -p "$data/applications"
sed "s|@BIN@|$bin|" assets/net.local.materialboard.desktop > "$data/applications/net.local.materialboard.desktop"
# Without this, running programs keep remembering that the icon was missing or old.
[ ! -f "$data/icons/hicolor/icon-theme.cache" ] || gtk-update-icon-cache -qft "$data/icons/hicolor" || true
dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 || true
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
echo "Installed. Open MaterialBoard from the app menu (quit and reopen it if it was running)."
