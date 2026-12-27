#!/usr/bin/env bash
set -euo pipefail

if command -v pm3 >/dev/null 2>&1; then
    pm3 kill >/dev/null 2>&1 || true
fi

rm -f "$HOME/.local/bin/pm3" "$HOME/.config/fish/completions/pm3.fish"
if [[ -f "/usr/local/bin/pm3" ]]; then
    if [[ "$EUID" -eq 0 ]]; then
        rm -f /usr/local/bin/pm3
    else
        sudo rm -f /usr/local/bin/pm3
    fi
fi

echo "[PM3] Uninstalled pm3 binary (your ~/.pm2 dumps and logs were kept untouched)."
