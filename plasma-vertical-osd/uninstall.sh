#!/usr/bin/env bash
set -euo pipefail

CUSTOM_QML_ROOT="$HOME/.local/share/plasma-custom-qml"
TARGET_OSD_DIR="$CUSTOM_QML_ROOT/org/kde/plasma/workspace/osd"
ENV_FILE="$HOME/.config/environment.d/plasma-osd.conf"

rm -rf "$TARGET_OSD_DIR"
rm -f "$ENV_FILE"

# Clean up empty parent directories if unused
rmdir --ignore-fail-on-non-empty -p \
    "$CUSTOM_QML_ROOT/org/kde/plasma/workspace" \
    "$CUSTOM_QML_ROOT/org/kde/plasma" \
    "$CUSTOM_QML_ROOT/org/kde" \
    "$CUSTOM_QML_ROOT/org" \
    "$CUSTOM_QML_ROOT" 2>/dev/null || true

if command -v systemctl >/dev/null 2>&1; then
    systemctl --user unset-environment QML_IMPORT_PATH || true
    if systemctl --user is-active --quiet plasma-plasmashell.service; then
        echo "Restarting plasma-plasmashell.service..."
        systemctl --user restart plasma-plasmashell.service
    fi
fi

echo "Custom vertical Plasma OSD uninstalled."
