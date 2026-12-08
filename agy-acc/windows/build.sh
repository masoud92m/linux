#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC_DIR="$SCRIPT_DIR/src"
API_DIR="/usr/lib/mono/4.7.2-api"

if [ ! -d "$API_DIR" ]; then
    API_DIR="/usr/lib/mono/4.5-api"
fi

echo "=== Building agy-acc for Windows (.NET Framework 4.x) ==="

# 1. Compile core CLI + TUI executable (agy-acc.exe)
csc -nologo -optimize+ -target:exe -platform:anycpu \
    -nostdlib \
    -r:"$API_DIR/mscorlib.dll" \
    -r:"$API_DIR/System.dll" \
    -r:"$API_DIR/System.Core.dll" \
    -r:"$API_DIR/System.IO.Compression.dll" \
    -win32icon:"$SRC_DIR/agy-acc.ico" \
    -win32manifest:"$SRC_DIR/app.manifest" \
    -out:"$SRC_DIR/agy-acc.exe" \
    "$SRC_DIR/AgyAcc.cs"

# 2. Compile self-contained Windows installer (agy-acc-setup.exe)
csc -nologo -optimize+ -target:winexe -platform:anycpu \
    -nostdlib \
    -r:"$API_DIR/mscorlib.dll" \
    -r:"$API_DIR/System.dll" \
    -r:"$API_DIR/System.Core.dll" \
    -r:"$API_DIR/System.Drawing.dll" \
    -r:"$API_DIR/System.Windows.Forms.dll" \
    -win32icon:"$SRC_DIR/agy-acc.ico" \
    -win32manifest:"$SRC_DIR/app.manifest" \
    -resource:"$SRC_DIR/agy-acc.exe,agy-acc.exe" \
    -resource:"$SRC_DIR/agy-acc.ico,agy-acc.ico" \
    -resource:"$SRC_DIR/agy-acc-launcher.ps1,agy-acc-launcher.ps1" \
    -out:"$SCRIPT_DIR/agy-acc-setup.exe" \
    "$SRC_DIR/Installer.cs"

rm -f "$SRC_DIR/agy-acc.exe"

echo "Built successfully: $SCRIPT_DIR/agy-acc-setup.exe"
