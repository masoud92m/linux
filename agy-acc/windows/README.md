# Antigravity Account Manager for Windows (`agy-acc`)

Zero-dependency Windows port of `agy-acc`, built strictly on built-in Windows 10/11 components (`.NET Framework 4.x`, Win32 Credential Manager `advapi32.dll`, and Windows PowerShell).

## Install

Double-click **[`agy-acc-setup.exe`](./agy-acc-setup.exe)** on Windows (no Administrator / UAC rights required).

What the installer does automatically:
1. Installs `agy-acc.exe`, `agy-acc.ico`, `agy-acc-launcher.ps1`, and `uninstall.cmd` to `%LOCALAPPDATA%\agy-acc`.
2. Creates the Desktop shortcut **`agy-acc`** (and Start Menu shortcut) which opens Windows PowerShell directly into the interactive `agy-acc` TUI with Fish-style Tab-Completion preloaded.
3. Adds `%LOCALAPPDATA%\agy-acc` to your User `PATH` so `agy-acc` works from any PowerShell, Windows Terminal, or CMD window.
4. Registers `agy-acc` in Windows *Installed Apps* for clean one-click uninstallation.

Silent install / uninstall flags:
```powershell
.\agy-acc-setup.exe --silent
.\agy-acc-setup.exe --uninstall
```

## Usage

Double-click **`agy-acc`** on the Desktop, or run `agy-acc` in PowerShell:

```powershell
agy-acc                  # Launch interactive TUI
agy-acc status           # Show active account and list backups
agy-acc backup [name]    # Back up the current account
agy-acc new [name]       # Back up current account and log out for a new login
agy-acc switch [name|n]  # Switch to a saved backup account
agy-acc export           # Export all accounts to a .zip on Desktop
agy-acc restore <zip>    # Restore accounts from a .zip backup (compatible with Linux backups!)
agy-acc rename <o> <n>   # Rename a backup
agy-acc delete <name>    # Delete a backup
agy-acc uninstall        # Uninstall agy-acc (keeps saved backups in %LOCALAPPDATA%\agy-accounts)
```

## Rebuilding from Source (Optional)

- **On Windows** (uses built-in `.NET Framework` `csc.exe`, zero extra tools required):
  ```powershell
  powershell -ExecutionPolicy Bypass -File .\build.ps1
  ```
- **On Linux** (uses Mono `csc`):
  ```bash
  ./build.sh
  ```
