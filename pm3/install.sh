#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local/bin}"

if [[ "${1:-}" == "--system" ]]; then
    PREFIX="/usr/local/bin"
fi

if [[ -x "$SCRIPT_DIR/pm3" ]]; then
    BIN_SRC="$SCRIPT_DIR/pm3"
elif [[ -x "$SCRIPT_DIR/target/release/pm3" ]]; then
    BIN_SRC="$SCRIPT_DIR/target/release/pm3"
else
    echo "[PM3] Building release binary with Cargo..."
    (cd "$SCRIPT_DIR" && cargo build --release)
    BIN_SRC="$SCRIPT_DIR/target/release/pm3"
fi

if [[ "$PREFIX" == "/usr/local/bin" && "$EUID" -ne 0 ]]; then
    sudo install -Dm755 "$BIN_SRC" "$PREFIX/pm3"
else
    mkdir -p "$PREFIX"
    install -Dm755 "$BIN_SRC" "$PREFIX/pm3"
fi

# Install Fish completion automatically if Fish config directory exists
if [[ -d "$HOME/.config/fish" ]]; then
    mkdir -p "$HOME/.config/fish/completions"
    "$PREFIX/pm3" completion fish > "$HOME/.config/fish/completions/pm3.fish"
fi

echo "[PM3] Installed pm3 -> $PREFIX/pm3 ($(du -h "$PREFIX/pm3" | cut -f1))"
echo "[PM3] Run 'pm3 --help' or 'pm3 takeover' to import existing ~/.pm2 processes."
