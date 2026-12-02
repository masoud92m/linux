#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

FONT_SRC="$SCRIPT_DIR/NotoColorEmoji.ttf"
CONF_SRC="$SCRIPT_DIR/99-iran-lionsun-flag.conf"

DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}"

FONT_DEST_DIR="$DATA_DIR/fonts"
FONT_DEST="$FONT_DEST_DIR/NotoColorEmoji.ttf"
CONF_DEST_DIR="$CONFIG_DIR/fontconfig/conf.d"
CONF_DEST="$CONF_DEST_DIR/99-iran-lionsun-flag.conf"

SYSTEM_WIDE=false

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Installs the Lion and Sun Iran flag emoji override for Manjaro/Arch Linux.

Options:
  --system      Also install to /usr/share/fonts/noto/NotoColorEmoji.ttf and
                add NoExtract to /etc/pacman.conf (requires sudo).
  -h, --help    Show this help message.
EOF
}

for arg in "$@"; do
    case "$arg" in
        --system)    SYSTEM_WIDE=true ;;
        -h|--help)   usage; exit 0 ;;
        *)           echo "Unknown option: $arg" >&2; usage; exit 1 ;;
    esac
done

configure_firefox() {
    local pref_line='user_pref("font.name-list.emoji", "Noto Color Emoji");'
    local firefox_roots=(
        "$HOME/.mozilla/firefox"
        "$HOME/.var/app/org.mozilla.firefox/.mozilla/firefox"
    )

    for root in "${firefox_roots[@]}"; do
        [ -d "$root" ] || continue
        while IFS= read -r -d '' prof; do
            [ -f "$prof/prefs.js" ] || [ -f "$prof/times.json" ] || continue
            local user_js="$prof/user.js"
            if [ -f "$user_js" ] && grep -q 'font\.name-list\.emoji' "$user_js"; then
                sed -i 's|^user_pref("font\.name-list\.emoji",.*);$|'"$pref_line"'|' "$user_js"
            else
                printf '%s\n' "$pref_line" >> "$user_js"
            fi
            echo "Configured Firefox profile: $prof"
        done < <(find "$root" -mindepth 1 -maxdepth 1 -type d -print0)
    done
}

refresh_font_cache() {
    if command -v fc-cache >/dev/null 2>&1; then
        fc-cache -f "$FONT_DEST_DIR" 2>/dev/null || fc-cache -f
    fi
}

if [ ! -f "$FONT_SRC" ] || [ ! -f "$CONF_SRC" ]; then
    echo "Error: Missing NotoColorEmoji.ttf or 99-iran-lionsun-flag.conf in $SCRIPT_DIR" >&2
    exit 1
fi

mkdir -p "$FONT_DEST_DIR" "$CONF_DEST_DIR"
install -m 0644 "$FONT_SRC" "$FONT_DEST"
install -m 0644 "$CONF_SRC" "$CONF_DEST"
echo "Installed font to: $FONT_DEST"
echo "Installed fontconfig rule to: $CONF_DEST"

configure_firefox
refresh_font_cache

if [ "$SYSTEM_WIDE" = true ]; then
    echo "Applying system-wide override (requires sudo)..."
    sudo install -Dm 0644 "$FONT_SRC" /usr/share/fonts/noto/NotoColorEmoji.ttf
    if ! grep -q '^NoExtract.*NotoColorEmoji\.ttf' /etc/pacman.conf; then
        if grep -q '^#NoExtract' /etc/pacman.conf; then
            sudo sed -i '/^#NoExtract/a NoExtract = usr/share/fonts/noto/NotoColorEmoji.ttf' /etc/pacman.conf
        else
            printf '\nNoExtract = usr/share/fonts/noto/NotoColorEmoji.ttf\n' | sudo tee -a /etc/pacman.conf >/dev/null
        fi
    fi
    sudo fc-cache -f /usr/share/fonts/noto
    echo "Applied system-wide override and pacman NoExtract rule."
fi

echo ""
echo "Done! Restart open browsers or apps (Firefox, Brave, Telegram, etc.) to see the new flag."
