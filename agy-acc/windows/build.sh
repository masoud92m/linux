#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC_DIR="$SCRIPT_DIR/src"
API_DIR="/usr/lib/mono/4.7.2-api"

if [ ! -d "$API_DIR" ]; then
    API_DIR="/usr/lib/mono/4.5-api"
fi

echo "=== Building portable agy-acc.exe for Windows (.NET Framework 4.x) ==="

# Compile standalone portable CLI + TUI executable (agy-acc.exe)
csc -nologo -optimize+ -target:exe -platform:anycpu \
    -nostdlib \
    -r:"$API_DIR/mscorlib.dll" \
    -r:"$API_DIR/System.dll" \
    -r:"$API_DIR/System.Core.dll" \
    -r:"$API_DIR/System.IO.Compression.dll" \
    -win32icon:"$SRC_DIR/agy-acc.ico" \
    -win32manifest:"$SRC_DIR/app.manifest" \
    -out:"$SCRIPT_DIR/agy-acc.exe" \
    "$SRC_DIR/AgyAcc.cs"

echo "Built successfully: $SCRIPT_DIR/agy-acc.exe"
