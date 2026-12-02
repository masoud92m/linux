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
