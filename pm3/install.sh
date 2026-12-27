#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Colors
RESET="\033[0m"
BOLD="\033[1m"
DIM="\033[2m"
GREEN="\033[32m"
RED="\033[31m"
YELLOW="\033[33m"
CYAN="\033[36m"

ACTION_MODE="menu"
for arg in "$@"; do
    case "$arg" in
        --install|--activate-pm3|--system)
            ACTION_MODE="install_pm3"
            ;;
        --rollback|--restore-pm2)
            ACTION_MODE="restore_pm2"
            ;;
        --status)
            ACTION_MODE="status_only"
            ;;
        -h|--help)
            cat <<EOF
Usage: sudo ./install.sh [OPTIONS]

Interactive installer & zero-downtime switcher between PM2 (Node.js) and PM3 (Rust).
Both share ~/.pm2 (dump.pm2, logs, pids, module_conf.json), and PM2 is never deleted.

Options:
  (no args)        Show live status dashboard and interactive menu (Install PM3 / Rollback to PM2 / Exit)
  --install        Non-interactively install /usr/local/bin/pm3 and migrate from PM2 to PM3
  --restore-pm2    Non-interactively switch back from PM3 to PM2
  --status         Print current PM2 / PM3 status and exit
  -h, --help       Show this help message
EOF
            exit 0
            ;;
        *)
            echo -e "${RED}Unknown option: $arg${RESET}" >&2
            exit 1
            ;;
    esac
done

# Auto-elevate with sudo if not root (unless --status only)
if [[ "$EUID" -ne 0 && "$ACTION_MODE" != "status_only" ]]; then
    echo -e "${CYAN}[PM3] Elevating with sudo...${RESET}"
    exec sudo -E bash "$0" "$@"
fi

# Resolve real non-root target user & home directory under sudo
if [[ -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
    TARGET_USER="$SUDO_USER"
elif [[ "$EUID" -ne 0 ]]; then
    TARGET_USER="${USER:-$(id -un)}"
else
    LOGGED_USER="$(logname 2>/dev/null || true)"
    TARGET_USER="${LOGGED_USER:-root}"
fi

TARGET_HOME="$(getent passwd "$TARGET_USER" 2>/dev/null | cut -d: -f6 || true)"
if [[ -z "$TARGET_HOME" ]]; then
    if [[ "$TARGET_USER" == "root" ]]; then
        TARGET_HOME="/root"
    else
        TARGET_HOME="/home/$TARGET_USER"
    fi
fi

PM2_HOME_DIR="${PM2_HOME:-$TARGET_HOME/.pm2}"
BACKUP_DIR="$PM2_HOME_DIR/backups"
PM2_SERVICE="pm2-${TARGET_USER}.service"
PM3_SERVICE="pm3-${TARGET_USER}.service"
PM2_SERVICE_PATH="/etc/systemd/system/${PM2_SERVICE}"
PM3_SERVICE_PATH="/etc/systemd/system/${PM3_SERVICE}"
PM2_SERVICE_BAK="$BACKUP_DIR/${PM2_SERVICE}.bak"
DEST_BIN="/usr/local/bin/pm3"

# Build rich PATH including user's Node/NVM/Bun/Cargo/Local bins so pm2 & cargo are always found under sudo
build_user_path() {
    local extra_dirs=(
        "$TARGET_HOME/.local/bin"
        "$TARGET_HOME/.cargo/bin"
        "$TARGET_HOME/.bun/bin"
        "$TARGET_HOME/.volta/bin"
        "$TARGET_HOME/.fnm/current/bin"
        "/usr/local/sbin"
        "/usr/local/bin"
        "/usr/sbin"
        "/usr/bin"
        "/sbin"
        "/bin"
    )
    # Include latest NVM node bin if installed in ~/.nvm
    if [[ -d "$TARGET_HOME/.nvm/versions/node" ]]; then
        local latest_nvm
        latest_nvm="$(find "$TARGET_HOME/.nvm/versions/node" -maxdepth 2 -type d -name bin 2>/dev/null | sort -V | tail -n1 || true)"
        if [[ -n "$latest_nvm" ]]; then
            extra_dirs=("$latest_nvm" "${extra_dirs[@]}")
        fi
    fi
    local joined
    joined="$(IFS=:; echo "${extra_dirs[*]}")"
    echo "${joined}:${PATH}"
}

USER_PATH="$(build_user_path)"

run_as_user() {
    if [[ "$EUID" -eq 0 && "$TARGET_USER" != "root" ]]; then
        sudo -u "$TARGET_USER" -H env HOME="$TARGET_HOME" USER="$TARGET_USER" LOGNAME="$TARGET_USER" PM2_HOME="$PM2_HOME_DIR" PATH="$USER_PATH" "$@"
    else
        env HOME="$TARGET_HOME" PM2_HOME="$PM2_HOME_DIR" PATH="$USER_PATH" "$@"
    fi
}

find_in_user_path() {
    local bin_name="$1"
    PATH="$USER_PATH" command -v "$bin_name" 2>/dev/null || true
}

has_systemd() {
    [[ -d /run/systemd/system ]] && command -v systemctl >/dev/null 2>&1
}

pid_is_alive() {
    local pid_file="$1"
    if [[ -f "$pid_file" ]]; then
        local pid
        pid="$(tr -d '[:space:]' < "$pid_file" 2>/dev/null || true)"
        if [[ "$pid" =~ ^[0-9]+$ && "$pid" -gt 0 ]] && kill -0 "$pid" 2>/dev/null; then
            echo "$pid"
            return 0
        fi
    fi
    return 1
}

pid_rss_human() {
    local pid="$1"
    if [[ -r "/proc/$pid/status" ]]; then
        local kb
        kb="$(awk '/^VmRSS:/ {print $2}' "/proc/$pid/status" 2>/dev/null || echo 0)"
        if [[ "$kb" -ge 1024 ]]; then
            awk -v k="$kb" 'BEGIN { printf "%.1f MB", k / 1024.0 }'
        else
            echo "${kb} KB"
        fi
    else
        echo "-"
    fi
}

count_dump_apps() {
    local dump="$PM2_HOME_DIR/dump.pm2"
    if [[ ! -f "$dump" ]]; then
        echo "0 (no dump.pm2 yet)"
        return
    fi
    local cnt
    cnt="$(grep -o '"pm_exec_path"' "$dump" 2>/dev/null | wc -l | tr -d ' ')"
    echo "${cnt} saved service(s)"
}

service_state_label() {
    local svc_name="$1"
    local svc_path="$2"
    local bak_path="${3:-}"
    if ! has_systemd; then
        echo -e "${DIM}no-systemd${RESET}"
        return
    fi
    if [[ -f "$svc_path" ]]; then
        local en act
        en="$(systemctl is-enabled "$svc_name" 2>/dev/null || echo disabled)"
        act="$(systemctl is-active "$svc_name" 2>/dev/null || echo inactive)"
        if [[ "$en" == "enabled" ]]; then
            echo -e "${GREEN}enabled${RESET} (${act})"
        else
            echo -e "${YELLOW}${en}${RESET} (${act})"
        fi
    elif [[ -n "$bak_path" && -f "$bak_path" ]]; then
        echo -e "${YELLOW}disabled (backed up for 1-click rollback)${RESET}"
    else
        echo -e "${DIM}not installed${RESET}"
    fi
}

print_status_dashboard() {
    local pm2_bin pm3_bin pm2_pid pm3_pid
    pm2_bin="$(find_in_user_path pm2)"
    pm3_bin="$( [[ -x "$DEST_BIN" ]] && echo "$DEST_BIN" || find_in_user_path pm3 )"
    pm2_pid="$(pid_is_alive "$PM2_HOME_DIR/pm2.pid" || true)"
    pm3_pid="$(pid_is_alive "$PM2_HOME_DIR/pm3.pid" || true)"

    local active_mgr
    if [[ -n "$pm3_pid" && -n "$pm2_pid" ]]; then
        active_mgr="${YELLOW}BOTH RUNNING (ready to consolidate)${RESET}"
    elif [[ -n "$pm3_pid" ]]; then
        active_mgr="${BOLD}${GREEN}PM3 (Rust)${RESET}"
    elif [[ -n "$pm2_pid" ]]; then
        active_mgr="${BOLD}${YELLOW}PM2 (Node.js)${RESET}"
    else
        active_mgr="${DIM}NONE RUNNING${RESET}"
    fi

    echo ""
    echo -e "${BOLD}${CYAN}╔══════════════════════════════════════════════════════════════════════════╗${RESET}"
    echo -e "${BOLD}${CYAN}║               PM3 / PM2 Manager — Live System Status                    ║${RESET}"
    echo -e "${BOLD}${CYAN}╚══════════════════════════════════════════════════════════════════════════╝${RESET}"
    echo -e "  Target User      : ${BOLD}${TARGET_USER}${RESET} (${TARGET_HOME})"
    echo -e "  Shared Folder    : ${BOLD}${PM2_HOME_DIR}${RESET}  [$(count_dump_apps)]"
    echo -e "  Active Manager   : ${active_mgr}"
    echo -e "${DIM}  ────────────────────────────────────────────────────────────────────────${RESET}"

    # PM3 section
    if [[ -n "$pm3_bin" ]]; then
        local pm3_ver
        pm3_ver="$("$pm3_bin" --version 2>/dev/null || echo unknown)"
        echo -e "  ${BOLD}PM3 (Rust)${RESET}       : ${GREEN}installed${RESET} (${pm3_bin} v${pm3_ver})"
    else
        echo -e "  ${BOLD}PM3 (Rust)${RESET}       : ${YELLOW}not installed in /usr/local/bin yet${RESET}"
    fi
    if [[ -n "$pm3_pid" ]]; then
        echo -e "    ├─ Daemon      : ${GREEN}RUNNING${RESET} (PID ${pm3_pid}, RAM $(pid_rss_human "$pm3_pid"))"
    else
        echo -e "    ├─ Daemon      : ${DIM}stopped${RESET}"
    fi
    echo -e "    └─ Boot Startup: $(service_state_label "$PM3_SERVICE" "$PM3_SERVICE_PATH")"

    # PM2 section
    if [[ -n "$pm2_bin" ]]; then
        echo -e "  ${BOLD}PM2 (Node.js)${RESET}    : ${GREEN}installed & preserved${RESET} (${pm2_bin})"
    else
        echo -e "  ${BOLD}PM2 (Node.js)${RESET}    : ${DIM}not installed on system${RESET}"
    fi
    if [[ -n "$pm2_pid" ]]; then
        echo -e "    ├─ Daemon      : ${YELLOW}RUNNING${RESET} (PID ${pm2_pid}, RAM $(pid_rss_human "$pm2_pid"))"
    else
        echo -e "    ├─ Daemon      : ${DIM}stopped${RESET}"
    fi
    echo -e "    └─ Boot Startup: $(service_state_label "$PM2_SERVICE" "$PM2_SERVICE_PATH" "$PM2_SERVICE_BAK")"
    echo -e "${DIM}  ────────────────────────────────────────────────────────────────────────${RESET}"
}

resolve_or_build_pm3_binary() {
    if [[ -x "$SCRIPT_DIR/pm3" ]]; then
        echo "$SCRIPT_DIR/pm3"
        return 0
    fi
    if [[ -x "$SCRIPT_DIR/target/release/pm3" ]]; then
        echo "$SCRIPT_DIR/target/release/pm3"
        return 0
    fi
    local cargo_bin
    cargo_bin="$(find_in_user_path cargo)"
    if [[ -f "$SCRIPT_DIR/Cargo.toml" && -n "$cargo_bin" ]]; then
        echo -e "${CYAN}[PM3] Building optimized release binary with Cargo (as ${TARGET_USER})...${RESET}" >&2
        (cd "$SCRIPT_DIR" && run_as_user "$cargo_bin" build --release) >&2
        echo "$SCRIPT_DIR/target/release/pm3"
        return 0
    fi

    # Fallback on bare servers without Rust toolchain: fetch latest static musl release from GitHub
    local arch target_triple tmp_dl
    arch="$(uname -m)"
    case "$arch" in
        x86_64|amd64)  target_triple="x86_64-unknown-linux-musl" ;;
        aarch64|arm64) target_triple="aarch64-unknown-linux-musl" ;;
        *)
            echo -e "${RED}[PM3] Unsupported architecture '$arch' and Cargo not found.${RESET}" >&2
            return 1
            ;;
    esac
    tmp_dl="$(mktemp -d)"
    local url="https://github.com/masoud92m/linux/releases/download/pm3-v0.1.0/pm3-${target_triple}.tar.gz"
    echo -e "${CYAN}[PM3] Downloading static portable binary (${target_triple})...${RESET}" >&2
    curl -fsSL "$url" | tar -xz -C "$tmp_dl" pm3
    chmod +x "$tmp_dl/pm3"
    echo "$tmp_dl/pm3"
}

install_and_activate_pm3() {
    echo ""
    echo -e "${BOLD}${CYAN}==> Step 1/4: Installing PM3 binary to ${DEST_BIN}...${RESET}"
    local bin_src
    bin_src="$(resolve_or_build_pm3_binary)"
    install -Dm755 "$bin_src" "$DEST_BIN"

    run_as_user mkdir -p "$PM2_HOME_DIR" "$BACKUP_DIR"

    # Install Fish completion if Fish config exists
    if [[ -d "$TARGET_HOME/.config/fish" ]]; then
        run_as_user mkdir -p "$TARGET_HOME/.config/fish/completions"
        run_as_user bash -c "'$DEST_BIN' completion fish > '$TARGET_HOME/.config/fish/completions/pm3.fish'"
    fi
    echo -e "  ${GREEN}✔ Installed ${DEST_BIN} ($("$DEST_BIN" --version))${RESET}"

    echo -e "${BOLD}${CYAN}==> Step 2/4: Saving & gracefully disabling PM2 (keeping PM2 installed for rollback)...${RESET}"
    local pm2_bin pm2_pid
    pm2_bin="$(find_in_user_path pm2)"
    pm2_pid="$(pid_is_alive "$PM2_HOME_DIR/pm2.pid" || true)"

    if [[ -n "$pm2_bin" && -n "$pm2_pid" ]]; then
        echo "  Saving active PM2 process list to $PM2_HOME_DIR/dump.pm2..."
        run_as_user "$pm2_bin" save >/dev/null 2>&1 || true
    fi

    if [[ -f "$PM2_HOME_DIR/dump.pm2" ]]; then
        run_as_user cp -f "$PM2_HOME_DIR/dump.pm2" "$BACKUP_DIR/pre-pm3-switch.dump.pm2"
    fi

    if has_systemd && [[ -f "$PM2_SERVICE_PATH" ]]; then
        echo "  Backing up ${PM2_SERVICE_PATH} -> ${PM2_SERVICE_BAK}"
        cp -f "$PM2_SERVICE_PATH" "$PM2_SERVICE_BAK"
        chown "$TARGET_USER":"$(id -gn "$TARGET_USER")" "$PM2_SERVICE_BAK" 2>/dev/null || true
        # Stop & disable PM2 systemd unit cleanly
        systemctl disable --now "$PM2_SERVICE" >/dev/null 2>&1 || true
        rm -f "$PM2_SERVICE_PATH"
        systemctl daemon-reload
        echo -e "  ${GREEN}✔ Unstartup & stopped ${PM2_SERVICE} (backup saved)${RESET}"
    fi

    # Ensure no leftover user-level PM2 daemon is still running
    if [[ -n "$pm2_bin" ]] && pid_is_alive "$PM2_HOME_DIR/pm2.pid" >/dev/null 2>&1; then
        run_as_user "$pm2_bin" kill >/dev/null 2>&1 || true
    fi
    if pm2_pid="$(pid_is_alive "$PM2_HOME_DIR/pm2.pid" || true)" && [[ -n "$pm2_pid" ]]; then
        kill -TERM "$pm2_pid" 2>/dev/null || true
        sleep 0.5
    fi

    echo -e "${BOLD}${CYAN}==> Step 3/4: Registering PM3 boot startup & resurrecting services...${RESET}"
    # Stop existing user-session pm3 daemon first so systemd owns the clean service cgroup
    if pid_is_alive "$PM2_HOME_DIR/pm3.pid" >/dev/null 2>&1; then
        run_as_user "$DEST_BIN" save >/dev/null 2>&1 || true
        run_as_user "$DEST_BIN" kill >/dev/null 2>&1 || true
    fi

    if has_systemd; then
        env PATH="$USER_PATH" "$DEST_BIN" startup systemd -u "$TARGET_USER" --hp "$TARGET_HOME"
        if [[ -f "$PM2_HOME_DIR/dump.pm2" ]]; then
            systemctl restart "$PM3_SERVICE"
        else
            # Start empty daemon & freeze dump so systemd service stays online cleanly
            run_as_user "$DEST_BIN" ping >/dev/null
            run_as_user "$DEST_BIN" save --force >/dev/null 2>&1 || true
            run_as_user "$DEST_BIN" kill >/dev/null 2>&1 || true
            systemctl restart "$PM3_SERVICE"
        fi
    else
        if [[ -f "$PM2_HOME_DIR/dump.pm2" ]]; then
            run_as_user "$DEST_BIN" resurrect
        else
            run_as_user "$DEST_BIN" ping
        fi
    fi

    run_as_user "$DEST_BIN" save --force >/dev/null 2>&1 || true

    echo -e "${BOLD}${CYAN}==> Step 4/4: Verifying active PM3 processes:${RESET}"
    run_as_user "$DEST_BIN" ls
    echo ""
    echo -e "${BOLD}${GREEN}✔ Migration complete! PM3 is now active on ${PM2_HOME_DIR} and enabled on boot.${RESET}"
    echo -e "${DIM}  (PM2 was NOT deleted — run 'sudo ./install.sh' anytime and choose Option 2 to switch back to PM2.)${RESET}"
}

rollback_to_pm2() {
    echo ""
    local pm2_bin
    pm2_bin="$(find_in_user_path pm2)"
    if [[ -z "$pm2_bin" ]]; then
        echo -e "${RED}[ERROR] 'pm2' binary was not found on this system (checked PATH: $USER_PATH).${RESET}"
        echo "Install PM2 first (npm i -g pm2) before rolling back."
        exit 1
    fi

    echo -e "${BOLD}${CYAN}==> Step 1/4: Saving current PM3 process list to ${PM2_HOME_DIR}/dump.pm2...${RESET}"
    if [[ -x "$DEST_BIN" ]] && pid_is_alive "$PM2_HOME_DIR/pm3.pid" >/dev/null 2>&1; then
        run_as_user "$DEST_BIN" save >/dev/null 2>&1 || true
    fi

    echo -e "${BOLD}${CYAN}==> Step 2/4: Stopping PM3 & removing PM3 boot startup...${RESET}"
    if has_systemd && [[ -f "$PM3_SERVICE_PATH" ]]; then
        systemctl disable --now "$PM3_SERVICE" >/dev/null 2>&1 || true
        rm -f "$PM3_SERVICE_PATH"
        systemctl daemon-reload
        echo -e "  ${GREEN}✔ Disabled & removed ${PM3_SERVICE}${RESET}"
    fi
    if [[ -x "$DEST_BIN" ]] && pid_is_alive "$PM2_HOME_DIR/pm3.pid" >/dev/null 2>&1; then
        run_as_user "$DEST_BIN" kill >/dev/null 2>&1 || true
    fi

    echo -e "${BOLD}${CYAN}==> Step 3/4: Re-enabling PM2 boot startup & resurrecting services...${RESET}"
    if has_systemd; then
        if [[ -f "$PM2_SERVICE_BAK" ]]; then
            cp -f "$PM2_SERVICE_BAK" "$PM2_SERVICE_PATH"
            chmod 644 "$PM2_SERVICE_PATH"
            systemctl daemon-reload
            systemctl enable "$PM2_SERVICE"
            systemctl restart "$PM2_SERVICE"
            echo -e "  ${GREEN}✔ Restored original ${PM2_SERVICE} from backup and started it${RESET}"
        else
            env PATH="$USER_PATH" "$pm2_bin" startup systemd -u "$TARGET_USER" --hp "$TARGET_HOME" || true
            if [[ -f "$PM2_SERVICE_PATH" ]]; then
                systemctl enable "$PM2_SERVICE" >/dev/null 2>&1 || true
                systemctl restart "$PM2_SERVICE" || run_as_user "$pm2_bin" resurrect
            else
                run_as_user "$pm2_bin" resurrect
            fi
        fi
    else
        run_as_user "$pm2_bin" resurrect
    fi

    run_as_user "$pm2_bin" save >/dev/null 2>&1 || true

    echo -e "${BOLD}${CYAN}==> Step 4/4: Verifying active PM2 processes:${RESET}"
    run_as_user "$pm2_bin" ls
    echo ""
    echo -e "${BOLD}${GREEN}✔ Switched back to PM2! (${PM2_SERVICE} is active and managing ${PM2_HOME_DIR}).${RESET}"
}

# Execute non-interactive mode if requested via flag
case "$ACTION_MODE" in
    status_only)
        print_status_dashboard
        exit 0
        ;;
    install_pm3)
        print_status_dashboard
        install_and_activate_pm3
        exit 0
        ;;
    restore_pm2)
        print_status_dashboard
        rollback_to_pm2
        exit 0
        ;;
esac

# Interactive menu loop
print_status_dashboard
echo ""
echo -e "  ${BOLD}Select an action:${RESET}"
echo -e "    ${BOLD}${GREEN}1)${RESET} Install & Switch to ${BOLD}PM3${RESET}  ${DIM}(Copy to /usr/local/bin, stop & unstartup PM2, startup PM3 & resurrect apps)${RESET}"
echo -e "    ${BOLD}${YELLOW}2)${RESET} Rollback & Switch to ${BOLD}PM2${RESET} ${DIM}(Save state, stop & unstartup PM3, re-enable PM2 startup & resurrect apps)${RESET}"
echo -e "    ${BOLD}3)${RESET} Exit"
echo ""
read -rp "  Enter choice [1-3]: " choice

case "${choice:-3}" in
    1)
        install_and_activate_pm3
        ;;
    2)
        rollback_to_pm2
        ;;
    3|q|Q|"")
        echo "Exited without changes."
        exit 0
        ;;
    *)
        echo -e "${RED}Invalid choice: $choice${RESET}" >&2
        exit 1
        ;;
esac
