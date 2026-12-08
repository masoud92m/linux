# Antigravity Account Manager (`agy-acc`)

Fish shell function + terminal UI (TUI) to switch between Antigravity accounts on Linux (Manjaro/Arch).

## Install

```bash
chmod +x install.sh
./install.sh
```

## Usage

In Fish shell, run:

```fish
agy-acc
```

- **Up / Down**: Select backup account
- **Left / Right** (or `Tab`): Select action (`Switch`, `New Account`, `Rename`, `Delete`, `Quit`)
- **Enter**: Run selected action
- `Switch` and `New Account` automatically back up the currently logged-in account first.

CLI subcommands are also available (`agy-acc status`, `agy-acc new`, `agy-acc switch <name>`, `agy-acc help`).

## Windows Version

A standalone zero-dependency Windows installer is available in [`windows/agy-acc-setup.exe`](./windows/agy-acc-setup.exe) (see [`windows/README.md`](./windows/README.md)).
Double-click `agy-acc-setup.exe` on Windows 10/11 to install `agy-acc` to `%LOCALAPPDATA%\agy-acc`, add it to `PATH`, and create a Desktop shortcut that opens PowerShell directly into the interactive TUI.
