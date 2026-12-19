#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Install for the current user: a launcher in ~/.local/bin and a menu entry.
set -e
here=$(dirname "$(readlink -f "$0")")
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications"
ln -sf "$here/bin/soundbar-remote" "$HOME/.local/bin/soundbar-remote"
sed "s|^Exec=.*|Exec=$HOME/.local/bin/soundbar-remote|" \
    "$here/data/com.anydoby.SoundbarRemote.desktop" \
    > "$HOME/.local/share/applications/com.anydoby.SoundbarRemote.desktop"
update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
echo "Installed. Start \"Sound Bar Remote\" from the menu or run soundbar-remote."
