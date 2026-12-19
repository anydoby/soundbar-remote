#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Install for the current user: icons, a menu entry and ~/.local/bin/soundbar-remote.
#   ./install.sh          Python version (runs from this checkout)
#   ./install.sh rust     Rust version (builds rust/ with cargo first)
set -e
here=$(dirname "$(readlink -f "$0")")
bin="$HOME/.local/bin"
apps="$HOME/.local/share/applications"
icons="$HOME/.local/share/icons/hicolor"
mkdir -p "$bin" "$apps" "$icons/scalable/apps"

if [ "$1" = rust ]; then
    (cd "$here/rust" && cargo build --release)
    rm -f "$bin/soundbar-remote"
    install -m 755 "$here/rust/target/release/soundbar-remote" "$bin/soundbar-remote"
else
    ln -sf "$here/bin/soundbar-remote" "$bin/soundbar-remote"
fi

install -m 644 "$here/data/icons/com.anydoby.SoundbarRemote.svg" "$icons/scalable/apps/"
for dir in "$here"/data/icons/*x*; do
    size=$(basename "$dir")
    mkdir -p "$icons/$size/apps"
    install -m 644 "$dir/com.anydoby.SoundbarRemote.png" "$icons/$size/apps/"
done
gtk-update-icon-cache -q -t "$icons" 2>/dev/null || true

sed "s|^Exec=.*|Exec=$bin/soundbar-remote|" \
    "$here/data/com.anydoby.SoundbarRemote.desktop" > "$apps/com.anydoby.SoundbarRemote.desktop"
update-desktop-database "$apps" 2>/dev/null || true
echo "Installed. Start \"Sound Bar Remote\" from the menu or run soundbar-remote."
