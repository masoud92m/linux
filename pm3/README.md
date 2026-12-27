# PM3 — Ultra-Fast, Zero-Bloat, 100% PM2-Compatible Process Manager in Rust

**PM3** is a single-binary, portable process manager written in pure Rust that speaks **every PM2 command and every PM2 file format** (`~/.pm2/dump.pm2`, `dump.pm2.bak`, `logs/*`, `pids/*`, `module_conf.json`, `ecosystem.config.js/.cjs/.mjs/.json/.yaml/.toml`, `.env`) — **without requiring Node.js or any external runtime package**.

---

## Why PM3 Instead of Node PM2?

| Metric | PM2 (Node.js + `pm2-logrotate`) | **PM3 (Pure Static Rust)** |
| --- | --- | --- |
| **Runtime Dependencies** | Node.js + npm (~120+ MB) | **Zero** (single static `musl` binary, ~1 MB) |
| **Daemon Idle RAM (RSS)** | ~75 – 140 MB | **~1.5 – 2.5 MB** |
| **Daemon Idle CPU** | Constant `/proc` polling wakeups | **0.00% CPU** (`poll` + `SIGCHLD` self-pipe + `inotify`) |
| **High-Throughput Logging CPU** | Pipes stdout/stderr through V8 loop | **0.00% Daemon CPU** (direct kernel `O_APPEND` FD redirection) |
| **Log Rotation (`pm2-logrotate`)** | Extra 60 MB Node worker process | **Built-in native streaming Gzip rotator (0 extra RAM)** |
| **Static/SPA Web Server (`serve`)** | Spawns Node HTTP server | **Built-in native Rust HTTP/1.1 + SPA + Basic-Auth server** |
| **`ecosystem.config.js` Parsing** | Requires `node` installed | **Native zero-Node JS/JSON5/YAML/TOML parser** |

---

## Full PM2 File & Ecosystem Compatibility

PM3 operates directly on `$PM2_HOME` (`~/.pm2` by default, or `$PM3_HOME` if you want isolated storage):

- **Dumps & Backups**:
  - `~/.pm2/dump.pm2` & automatic `~/.pm2/dump.pm2.bak` rotation + corruption fallback
  - Lossless round-trip preservation of PM2 fields (`pm_exec_path`, `pm_cwd`, `exec_interpreter`, `exec_mode`, `args`, `node_args`, `env`, `pm_out_log_path`, `pm_err_log_path`, `pm_pid_path`, `merge_logs`, `autorestart`, `autostart`, `restart_delay`, `restart_time`, `unique_id`, `axm_*`, `vizion`, etc.)
  - Named snapshots (`pm3 save --snapshot before-upgrade`) & portable compressed archives (`pm3 backup create` -> `.pm3bak.gz`, `pm3 backup restore`)
- **Logs & PIDs**:
  - `~/.pm2/logs/<name>-out.log`, `<name>-error.log`, `<name>-out-<id>.log`, rotated `<name>-out__YYYY-MM-DD_HH-MM-SS.log.gz`
  - `~/.pm2/pids/<name>-<id>.pid`
  - Reverse-chunk `O(1)` tailing: opens and tails **1 GB+ log files in < 0.2 ms**
- **Module Config**:
  - `~/.pm2/module_conf.json` (`pm2-logrotate:max_size`, `retain`, `compress`, `workerInterval`) automatically honored natively
- **Ecosystem Files**:
  - `ecosystem.config.js`, `.cjs`, `.mjs`, `.json`, `.json5`, `.yaml`, `.yml`, `.toml`, `process.json`, `package.json`, `.env`

---

## Quick Start

### 1. One-Command Interactive Switcher (`sudo ./install.sh`)
Run the interactive installer to view live PM2/PM3 status, migrate all running PM2 services + boot `systemd` startup to PM3 in one click (without uninstalling PM2!), or switch back to PM2 anytime:
```bash
sudo ./install.sh
```
Menu options:
1. **Install & Switch to PM3** — installs `/usr/local/bin/pm3`, saves `pm2`, backs up & disables `pm2-<user>.service`, enables `pm3-<user>.service`, and resurrects all `~/.pm2/dump.pm2` services under PM3.
2. **Rollback & Switch to PM2** — saves `pm3`, disables `pm3-<user>.service`, restores `pm2-<user>.service`, and resurrects all services back under PM2.
3. **Exit**

### 2. Everyday Commands (100% PM2 Muscle-Memory)
```bash
# Start scripts, binaries, shell commands, or ecosystem files
pm3 start app.js --name api -i max --max-memory-restart 256M
pm3 start "./frpc -c frpc.toml" --name frpc
pm3 start ecosystem.config.js --env production

# Inspect & monitor
pm3 ls                    # Crisp PM2 table (id, name, mode, pid, uptime, ↺, status, cpu, mem)
pm3 monit                 # Interactive full-screen TUI dashboard (0-dependency ANSI + termios)
pm3 describe api          # Full metadata, Git branch/commit, log sizes, child tree PIDs
pm3 jlist                 # 100% PM2-schema JSON output for scripts & monitoring tools

# Lifecycle & scaling
pm3 restart api --update-env
pm3 reload api            # Rolling sequential zero-downtime reload across instances
pm3 scale api +2          # Dynamically scale up/down
pm3 stop all
pm3 delete api

# Logs & built-in log rotation
pm3 logs                  # Zero-CPU inotify live log streaming
pm3 logs frpc --lines 100 --err
pm3 flush                 # Safe in-place truncation (no sparse null-byte holes)
pm3 set pm2-logrotate:max_size 20M
pm3 set pm2-logrotate:retain 15
pm3 set pm2-logrotate:compress true

# Save, resurrect, & portable backups
pm3 save                  # Writes ~/.pm2/dump.pm2 + rotates dump.pm2.bak
pm3 resurrect             # Restores saved processes (auto-falls back to dump.pm2.bak)
pm3 backup create         # Bundles dump.pm2 + module_conf.json + log tails into .pm3bak.gz
pm3 backup restore <file.pm3bak.gz> --resurrect

# Built-in Static / SPA HTTP Server (zero Node needed)
pm3 serve ./dist 8080 --spa --name frontend

# Boot Startup & Remote Deploy
pm3 startup systemd --user          # Rootless systemd user service (or omit --user with sudo)
pm3 deploy ecosystem.config.js production setup
pm3 deploy ecosystem.config.js production
```

---

## Building Locally & Pushing to GitHub (Automated Multi-Arch Builds)

This repository includes [`.github/workflows/build-and-release.yml`](.github/workflows/build-and-release.yml), which automatically tests and compiles **portable static binaries** on GitHub's runners for:

- `x86_64-unknown-linux-musl` *(100% static Linux binary — works on any distro/kernel with zero packages)*
- `aarch64-unknown-linux-musl` *(100% static ARM64 Linux binary)*
- `aarch64-apple-darwin` *(macOS Apple Silicon)*
- `x86_64-apple-darwin` *(macOS Intel)*

### Push to GitHub & Trigger Automatic Build + Release
```bash
cd pm3
git init
git add .
git commit -m "feat: initial release of pm3 in Rust"
git branch -M main
git remote add origin git@github.com:<YOUR_USERNAME>/pm3.git
git push -u origin main

# Optional: push a version tag to automatically publish a GitHub Release with downloadable .tar.gz binaries:
git tag v0.1.0
git push origin v0.1.0
```

Every push to `main` uploads ready-to-download binaries under the **Actions** tab, and every `v*` tag automatically publishes a **GitHub Release** with `SHA256SUMS.txt`.

---

## License

MIT
