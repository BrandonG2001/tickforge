#!/bin/sh
# Install Tickforge for the current user so it shows up, with its icon, in the GNOME/KDE
# application menu. No root needed. The installed copy keeps its data in
# ~/.local/share/tickforge, not next to the executable.
#
#   ./install.sh               install or update
#   ./install.sh --uninstall   remove it again (your tasks are kept)
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
bin_file="$HOME/.local/bin/tickforge"
menu_dir="$data_home/applications"
icon_dir="$data_home/icons/hicolor/256x256/apps"

refresh_caches() {
    # Optional: desktops also notice the change on their own, just more slowly.
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$menu_dir" || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q "$data_home/icons/hicolor" || true
    fi
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin_file" "$menu_dir/tickforge.desktop" "$icon_dir/tickforge.png"
    refresh_caches
    echo "Tickforge removed. Your tasks in $data_home/tickforge were kept."
    exit 0
fi

mkdir -p "$(dirname "$bin_file")" "$menu_dir" "$icon_dir"
install -m 755 "$here/tickforge" "$bin_file"
install -m 644 "$here/tickforge.png" "$icon_dir/tickforge.png"
# Point the launcher at the full path, since ~/.local/bin is not always on PATH.
sed "s|^Exec=.*|Exec=\"$bin_file\"|" "$here/tickforge.desktop" >"$menu_dir/tickforge.desktop"
refresh_caches
echo "Tickforge installed. Open it from your application menu."
