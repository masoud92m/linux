# Linux Scripts & Customizations (Manjaro / KDE Plasma 6)

A collection of personal Linux scripts and desktop customizations, ordered below:

---

## 1. `agy-acc` — Antigravity Account Manager
Fish shell function + terminal UI (TUI) for backing up and switching between multiple Antigravity accounts.

- **Install:**
  ```bash
  cd agy-acc && chmod +x install.sh uninstall.sh
  ./install.sh
  ```
- **Usage:** Run `agy-acc` in Fish shell.
- **Uninstall:**
  ```bash
  ./uninstall.sh
  ```

---

## 2. `iran-lionsun-flag` — Lion and Sun Iran Flag Emoji
Replaces the Iran flag emoji with the Lion and Sun version across the system, browsers (Firefox / Brave), and Telegram.

- **Install (user-level):**
  ```bash
  cd iran-lionsun-flag && chmod +x install.sh uninstall.sh
  ./install.sh
  ```
  *(For system-wide install + `pacman.conf` `NoExtract` rule: `./install.sh --system`)*
- **Uninstall:**
  ```bash
  ./uninstall.sh
  ```

---

## 3. `plasma-matrix-lockscreen` — Live Matrix CRT Lock Screen
Turns the KDE Plasma 6 lock screen into a live GPU-rendered Matrix CRT monitor. Shows pure digital rain on lock (`Super + L`) and reveals the login prompt only on mouse movement or key press.

- **Install:**
  ```bash
  cd plasma-matrix-lockscreen && chmod +x install.sh uninstall.sh
  ./install.sh
  ```
- **Customize appearance:** `kcmshell6 kcm_screenlocker`
- **Uninstall & restore:**
  ```bash
  ./uninstall.sh
  ```

---

## 4. `plasma-vertical-osd` — Vertical Volume & Brightness OSD
Replaces the default KDE Plasma 6 OSD with a compact vertical overlay in the top-right corner of the primary monitor.

- **Install:**
  ```bash
  cd plasma-vertical-osd && chmod +x install.sh uninstall.sh
  ./install.sh
  ```
- **Uninstall & restore:**
  ```bash
  ./uninstall.sh
  ```

---

## 5. `pm3` — Ultra-Fast PM2-Compatible Process Manager (Rust)
Single-binary, zero-dependency, 100% PM2-compatible process supervisor written in Rust (~1.1 MB binary, ~3 MB RAM, 0% idle CPU via `poll` + `SIGCHLD` + `inotify`). Natively recognizes `~/.pm2/dump.pm2`, `dump.pm2.bak`, `logs/*`, `pids/*`, `module_conf.json`, and `ecosystem.config.js/.json/.yml/.toml` without requiring Node.js.

- **Install / Switch between PM2 & PM3 (Interactive Menu):**
  ```bash
  cd pm3 && sudo ./install.sh
  ```
  *(Shows live PM2/PM3 status, 1-click migration from PM2 to PM3 without deleting PM2, and 1-click rollback back to PM2.)*
- **Usage:** Run `pm3 ls`, `pm3 start ...`, `pm3 monit`, or `pm3 logs`.
- **Uninstall:**
  ```bash
  ./uninstall.sh
  ```
