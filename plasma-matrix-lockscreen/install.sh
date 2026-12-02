#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLUGIN_ID="org.masoud.matrixrain"
SRC_DIR="$SCRIPT_DIR/wallpaper/$PLUGIN_ID"
DEST_ROOT="$HOME/.local/share/plasma/wallpapers"
DEST_DIR="$DEST_ROOT/$PLUGIN_ID"
BACKUP_FILE="$HOME/.config/plasma-matrix-lockscreen.backup"

SYS_SHELL_DIR="/usr/share/plasma/shells/org.kde.plasma.desktop"
USER_SHELL_DIR="$HOME/.local/share/plasma/shells/org.kde.plasma.desktop"

# Recompile shader from source if qsb is available
QSB_BIN=""
if command -v qsb >/dev/null 2>&1; then
    QSB_BIN="$(command -v qsb)"
elif [[ -x "/usr/lib/qt6/bin/qsb" ]]; then
    QSB_BIN="/usr/lib/qt6/bin/qsb"
fi

if [[ -n "$QSB_BIN" && -f "$SCRIPT_DIR/shaders/matrix.frag" ]]; then
    mkdir -p "$SRC_DIR/contents/ui/shaders"
    "$QSB_BIN" --qt6 -o "$SRC_DIR/contents/ui/shaders/matrix.frag.qsb" "$SCRIPT_DIR/shaders/matrix.frag"
fi

# 1. Install live Matrix wallpaper plugin
mkdir -p "$DEST_ROOT"
rm -rf "$DEST_DIR"
cp -r "$SRC_DIR" "$DEST_DIR"

# 2. Install local Plasma Shell lockscreen override (pure Matrix on lock, login UI only on mouse/keyboard)
# Note: KPackage canonical-path security rejects symlinks outside the package root, so copy the shell package cleanly.
if [[ -d "$SYS_SHELL_DIR" && -f "$SCRIPT_DIR/lockscreen/LockScreenUi.qml" ]]; then
    rm -rf "$USER_SHELL_DIR"
    mkdir -p "$(dirname "$USER_SHELL_DIR")"
    cp -r "$SYS_SHELL_DIR" "$USER_SHELL_DIR"
    cp "$SCRIPT_DIR/lockscreen/LockScreenUi.qml" "$USER_SHELL_DIR/contents/lockscreen/LockScreenUi.qml"
fi

# 3. Save original lock screen config once so uninstall.sh can restore it cleanly
if [[ ! -f "$BACKUP_FILE" ]] && command -v kreadconfig6 >/dev/null 2>&1; then
    PREV_PLUGIN="$(kreadconfig6 --file kscreenlockerrc --group Greeter --key WallpaperPlugin --default "org.kde.image")"
    PREV_HIDE_CLOCK="$(kreadconfig6 --file kscreenlockerrc --group Greeter --group LnF --group General --key hideClockWhenIdle --default "false")"
    cat > "$BACKUP_FILE" <<EOF
PREV_PLUGIN=$PREV_PLUGIN
PREV_HIDE_CLOCK=$PREV_HIDE_CLOCK
EOF
fi

if command -v kwriteconfig6 >/dev/null 2>&1; then
    kwriteconfig6 --file kscreenlockerrc --group Greeter --key WallpaperPlugin "$PLUGIN_ID"
    kwriteconfig6 --file kscreenlockerrc --group Greeter --group LnF --group General --key hideClockWhenIdle "true"
fi

echo "Matrix Live Lock Screen ($PLUGIN_ID) installed successfully!"
echo "Wallpaper plugin: $DEST_DIR"
echo "LockScreen UI:    $USER_SHELL_DIR/contents/lockscreen/LockScreenUi.qml"
echo "Press Meta+L (Super+L) to lock your screen into pure Matrix monitor mode."
