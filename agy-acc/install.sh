#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FISH_CFG="${XDG_CONFIG_HOME:-$HOME/.config}/fish"
FUNC_DIR="$FISH_CFG/functions"
COMP_DIR="$FISH_CFG/completions"
BACKUP_DIR="$HOME/.local/share/agy-accounts"

echo "=== Antigravity Account Manager (agy-acc) Installer ==="

# 1. Check required tools
missing_pkgs=()
if ! command -v fish >/dev/null 2>&1; then
    echo "Error: 'fish' shell is not installed."
    exit 1
fi

if ! command -v python3 >/dev/null 2>&1; then
    missing_pkgs+=("python")
elif ! python3 -c "import curses" >/dev/null 2>&1; then
    echo "Error: Python 'curses' module is not available."
    exit 1
fi

if ! command -v secret-tool >/dev/null 2>&1; then
    missing_pkgs+=("libsecret")
fi

if ! command -v jq >/dev/null 2>&1; then
    missing_pkgs+=("jq")
fi

if [ ${#missing_pkgs[@]} -gt 0 ]; then
    echo "Missing dependencies: ${missing_pkgs[*]}"
    if command -v pacman >/dev/null 2>&1; then
        read -rp "Install missing packages with pacman now? [Y/n] " ans
        if [[ ! "$ans" =~ ^[Nn] ]]; then
            sudo pacman -S --needed "${missing_pkgs[@]}"
        else
            echo "Please install: sudo pacman -S --needed ${missing_pkgs[*]}"
            exit 1
        fi
    else
        echo "Please install the missing dependencies and re-run ./install.sh"
        exit 1
    fi
fi

# 2. Install Fish function, TUI, and completions
mkdir -p "$FUNC_DIR" "$COMP_DIR" "$BACKUP_DIR"
chmod 700 "$BACKUP_DIR"

install -m 644 "$SCRIPT_DIR/functions/agy-acc.fish" "$FUNC_DIR/agy-acc.fish"
install -m 755 "$SCRIPT_DIR/functions/_agy_acc_tui.py" "$FUNC_DIR/_agy_acc_tui.py"
install -m 644 "$SCRIPT_DIR/completions/agy-acc.fish" "$COMP_DIR/agy-acc.fish"

# 3. Verify syntax
fish -n "$FUNC_DIR/agy-acc.fish" "$COMP_DIR/agy-acc.fish"
python3 -m py_compile "$FUNC_DIR/_agy_acc_tui.py"

echo ""
echo "Installed successfully!"
echo "  Function   : $FUNC_DIR/agy-acc.fish"
echo "  TUI        : $FUNC_DIR/_agy_acc_tui.py"
echo "  Completion : $COMP_DIR/agy-acc.fish"
echo "  Backups    : $BACKUP_DIR"
echo ""
echo "Run 'agy-acc' in Fish to open the interactive account manager."
