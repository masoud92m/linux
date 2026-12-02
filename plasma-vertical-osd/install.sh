#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OSD_SRC_DIR="$SCRIPT_DIR/osd"

SYSTEM_OSD_DIR="/usr/lib/qt6/qml/org/kde/plasma/workspace/osd"
if [[ ! -d "$SYSTEM_OSD_DIR" && -d "/usr/lib64/qt6/qml/org/kde/plasma/workspace/osd" ]]; then
    SYSTEM_OSD_DIR="/usr/lib64/qt6/qml/org/kde/plasma/workspace/osd"
fi

if [[ ! -f "$SYSTEM_OSD_DIR/libplasmashell_osd.so" ]]; then
    echo "Error: Could not find libplasmashell_osd.so in $SYSTEM_OSD_DIR" >&2
    echo "Make sure KDE Plasma 6 (plasma-workspace) is installed." >&2
    exit 1
fi

CUSTOM_QML_ROOT="$HOME/.local/share/plasma-custom-qml"
TARGET_OSD_DIR="$CUSTOM_QML_ROOT/org/kde/plasma/workspace/osd"
ENV_DIR="$HOME/.config/environment.d"
ENV_FILE="$ENV_DIR/plasma-osd.conf"

mkdir -p "$TARGET_OSD_DIR" "$ENV_DIR"

PRIMARY_SCREEN=""
if command -v kscreen-doctor >/dev/null 2>&1; then
    PRIMARY_SCREEN="$(kscreen-doctor -o 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g' | awk '/^Output:/ { name=$3 } /priority 1$/ { print name; exit }')"
fi

sed "s/@PRIMARY_SCREEN@/${PRIMARY_SCREEN}/g" "$OSD_SRC_DIR/Osd.qml" > "$TARGET_OSD_DIR/Osd.qml"
cp "$OSD_SRC_DIR/OsdItem.qml" "$TARGET_OSD_DIR/OsdItem.qml"
cp "$OSD_SRC_DIR/qmldir" "$TARGET_OSD_DIR/qmldir"

ln -sf "$SYSTEM_OSD_DIR/libplasmashell_osd.so" "$TARGET_OSD_DIR/libplasmashell_osd.so"
if [[ -f "$SYSTEM_OSD_DIR/plasmashell_osd.qmltypes" ]]; then
    ln -sf "$SYSTEM_OSD_DIR/plasmashell_osd.qmltypes" "$TARGET_OSD_DIR/plasmashell_osd.qmltypes"
fi

echo "QML_IMPORT_PATH=$CUSTOM_QML_ROOT" > "$ENV_FILE"

if command -v systemctl >/dev/null 2>&1; then
    systemctl --user set-environment "QML_IMPORT_PATH=$CUSTOM_QML_ROOT" || true
    if systemctl --user is-active --quiet plasma-plasmashell.service; then
        echo "Restarting plasma-plasmashell.service..."
        systemctl --user restart plasma-plasmashell.service
    fi
fi

echo "Custom vertical Plasma OSD installed successfully!"
echo "Primary monitor:    ${PRIMARY_SCREEN:-auto}"
echo "Files installed to: $TARGET_OSD_DIR"
echo "Environment file:   $ENV_FILE"
