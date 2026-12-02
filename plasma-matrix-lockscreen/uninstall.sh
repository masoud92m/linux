#!/usr/bin/env bash
set -euo pipefail

PLUGIN_ID="org.masoud.matrixrain"
DEST_DIR="$HOME/.local/share/plasma/wallpapers/$PLUGIN_ID"
USER_SHELL_DIR="$HOME/.local/share/plasma/shells/org.kde.plasma.desktop"
BACKUP_FILE="$HOME/.config/plasma-matrix-lockscreen.backup"

PREV_PLUGIN="org.kde.image"
PREV_HIDE_CLOCK="false"

if [[ -f "$BACKUP_FILE" ]]; then
    # shellcheck disable=SC1090
    source "$BACKUP_FILE"
fi

if command -v kwriteconfig6 >/dev/null 2>&1; then
    kwriteconfig6 --file kscreenlockerrc --group Greeter --key WallpaperPlugin "${PREV_PLUGIN:-org.kde.image}"
    kwriteconfig6 --file kscreenlockerrc --group Greeter --group LnF --group General --key hideClockWhenIdle "${PREV_HIDE_CLOCK:-false}"
fi

rm -rf "$DEST_DIR"
rm -rf "$USER_SHELL_DIR"
rm -f "$BACKUP_FILE"

echo "Matrix Live Lock Screen uninstalled and previous settings restored."
