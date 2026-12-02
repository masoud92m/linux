#!/usr/bin/env bash
set -euo pipefail

FISH_CFG="${XDG_CONFIG_HOME:-$HOME/.config}/fish"
rm -f \
    "$FISH_CFG/functions/agy-acc.fish" \
    "$FISH_CFG/functions/_agy_acc_tui.py" \
    "$FISH_CFG/completions/agy-acc.fish"

echo "Uninstalled agy-acc from $FISH_CFG."
echo "Note: Your saved backups in ~/.local/share/agy-accounts were kept."
