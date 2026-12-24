#!/bin/bash
# Builds MaterialBoard and installs it for the current user, without root.
#
#   ./install.sh               install into ~/.local
#   ./install.sh --uninstall   remove it again; your sounds and settings stay
#
# For packages: PREFIX=/usr DESTDIR=/some/folder ./install.sh
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

id=io.github.radioactiverm.MaterialBoard
prefix=${PREFIX:-$HOME/.local}
bin=$prefix/bin/materialboard
root=${DESTDIR:-}$prefix
icons=$root/share/icons/hicolor
files=(
    "$root/bin/materialboard"
    "$icons/scalable/apps/$id.svg"
    "$root/share/applications/$id.desktop"
    "$root/share/metainfo/$id.metainfo.xml"
)

refresh_menu() {
    [ -z "${DESTDIR:-}" ] || return 0
    # Without this, running programs keep remembering that the icon was missing or old.
    [ ! -f "$icons/icon-theme.cache" ] || gtk-update-icon-cache -qft "$icons" || true
    dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 2>/dev/null || true
    if command -v kbuildsycoca6 >/dev/null; then kbuildsycoca6 >/dev/null 2>&1 || true; fi
}

case ${1:-} in
"") ;;
--uninstall)
    rm -fv "${files[@]}" "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/$id.desktop"
    refresh_menu
    echo "Removed. Your sounds and settings are still in ~/.local/share/materialboard and ~/.config/materialboard."
    exit
    ;;
*)
    sed -n '2,7s/^# \?//p' "$0"
    exit 1
    ;;
esac

if ! command -v cargo >/dev/null; then
    echo "Rust is needed to build MaterialBoard: https://rustup.rs" >&2
    exit 1
fi
cargo build --release --locked

install -Dm755 target/release/materialboard "${files[0]}"
install -Dm644 "assets/$id.svg" "${files[1]}"
install -Dm644 "assets/$id.desktop" "${files[2]}"
sed -i "s|@BIN@|$bin|" "${files[2]}"
install -Dm644 "assets/$id.metainfo.xml" "${files[3]}"
refresh_menu
[ -n "${DESTDIR:-}" ] || echo "Installed. Open MaterialBoard from the app menu (quit and reopen it if it was running)."
