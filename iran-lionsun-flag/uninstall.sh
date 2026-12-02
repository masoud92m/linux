#!/usr/bin/env bash
set -euo pipefail

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}"

FONT_DEST_DIR="$DATA_DIR/fonts"
FONT_DEST="$FONT_DEST_DIR/NotoColorEmoji.ttf"
CONF_DEST="$CONFIG_DIR/fontconfig/conf.d/99-iran-lionsun-flag.conf"

rm -f "$FONT_DEST" "$CONF_DEST"

firefox_roots=(
    "$HOME/.mozilla/firefox"
    "$HOME/.var/app/org.mozilla.firefox/.mozilla/firefox"
)

for root in "${firefox_roots[@]}"; do
    [ -d "$root" ] || continue
    while IFS= read -r -d '' prof; do
        user_js="$prof/user.js"
        if [ -f "$user_js" ]; then
            sed -i '/font\.name-list\.emoji/d' "$user_js"
            [ -s "$user_js" ] || rm -f "$user_js"
            echo "Cleaned Firefox profile: $prof"
        fi
    done < <(find "$root" -mindepth 1 -maxdepth 1 -type d -print0)
done

if command -v fc-cache >/dev/null 2>&1; then
    fc-cache -f "$FONT_DEST_DIR" 2>/dev/null || fc-cache -f
fi

echo "Uninstalled user-level Lion and Sun flag override."
echo "If you previously used --system, reinstall 'noto-fonts-emoji' and remove NoExtract from /etc/pacman.conf."
