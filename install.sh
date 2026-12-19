#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Build and install for the current user: ~/.local/bin/soundbar-remote,
# the icons and a menu entry.
set -e
here=$(dirname "$(readlink -f "$0")")
bin="$HOME/.local/bin"
apps="$HOME/.local/share/applications"
icons="$HOME/.local/share/icons/hicolor"
mkdir -p "$bin" "$apps" "$icons/scalable/apps"

(cd "$here" && cargo build --release)
rm -f "$bin/soundbar-remote"
install -m 755 "$here/target/release/soundbar-remote" "$bin/soundbar-remote"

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
