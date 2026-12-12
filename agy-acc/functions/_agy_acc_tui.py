#!/usr/bin/env python3
"""Interactive terminal UI for managing Antigravity accounts."""

import curses
import json
import locale
import os
import re
import shutil
import signal
import subprocess
import tempfile
import time
import zipfile
from datetime import datetime
from pathlib import Path

BACKUP_ROOT = Path.home() / ".local" / "share" / "agy-accounts"
APP_STORAGE = Path.home() / ".config" / "Antigravity" / "app_storage.json"
CRED_SCOPE = Path.home() / ".config" / "antigravity" / "credential-user-scope"
DESKTOP_FILE = Path.home() / ".local" / "share" / "applications" / "antigravity.desktop"
DESKTOP_DIR = Path.home() / "Desktop"
APP_BIN = Path.home() / ".Antigravity-x64" / "antigravity"

ACTIONS = ["Switch", "New Account", "Rename", "Delete", "Backup", "Restore", "Quit"]


def ensure_backup_root() -> None:
    BACKUP_ROOT.mkdir(parents=True, exist_ok=True)
    os.chmod(BACKUP_ROOT, 0o700)


def sanitize_name(raw: str) -> str:
    cleaned = re.sub(r"[/\\]", "_", raw.strip())
    if cleaned in ("", ".", ".."):
        return "_"
    return cleaned


def is_app_running() -> bool:
    res = subprocess.run(
        ["pgrep", "-x", "antigravity"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return res.returncode == 0


def has_keyring_token() -> bool:
    res = subprocess.run(
        ["secret-tool", "lookup", "service", "gemini", "username", "antigravity"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return res.returncode == 0


def read_keyring_token() -> bytes | None:
    res = subprocess.run(
        ["secret-tool", "lookup", "service", "gemini", "username", "antigravity"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    if res.returncode == 0 and res.stdout:
        return res.stdout
    return None


def store_keyring_token(token: bytes) -> bool:
    res = subprocess.run(
        [
            "secret-tool",
            "store",
            "--label=Password for 'antigravity' on 'gemini'",
            "service",
            "gemini",
            "username",
            "antigravity",
        ],
        input=token,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    return res.returncode == 0


def clear_keyring_token() -> None:
    subprocess.run(
        ["secret-tool", "clear", "service", "gemini", "username", "antigravity"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def read_app_storage() -> dict:
    if not APP_STORAGE.exists():
        return {}
    try:
        return json.loads(APP_STORAGE.read_text(encoding="utf-8"))
    except Exception:
        return {}


def write_app_storage_atomic(data: dict) -> None:
    APP_STORAGE.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_path = tempfile.mkstemp(dir=str(APP_STORAGE.parent), prefix=".app_storage.")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            json.dump(data, f, indent=2)
        os.replace(tmp_path, APP_STORAGE)
    except Exception:
        if os.path.exists(tmp_path):
            os.unlink(tmp_path)
        raise


def get_current_account() -> tuple[str, str, bool]:
    data = read_app_storage()
    username = str(data.get("agy.onboarding.lastLoginUsername") or "")
    is_gcp_tos = str(data.get("agy.onboarding.lastLoginIsGcpTos") or "false")
    return username, is_gcp_tos, has_keyring_token()


def list_backups() -> list[dict]:
    ensure_backup_root()
    items = []
    for entry in sorted(BACKUP_ROOT.iterdir(), key=lambda p: p.name.lower()):
        if not entry.is_dir():
            continue
        meta_path = entry / "meta.json"
        username = ""
        saved_at = ""
        if meta_path.exists():
            try:
                meta = json.loads(meta_path.read_text(encoding="utf-8"))
                username = meta.get("username", "")
                saved_at = meta.get("saved_at", "")
            except Exception:
                pass
        has_tok = (entry / "token").exists() and (entry / "token").stat().st_size > 0
        items.append(
            {
                "name": entry.name,
                "username": username,
                "saved_at": saved_at,
                "has_token": has_tok,
                "path": entry,
            }
        )
    return items


def stop_app() -> None:
    if not is_app_running():
        return
    subprocess.run(
        ["pkill", "-TERM", "-x", "antigravity"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    for _ in range(20):
        if not is_app_running():
            return
        time.sleep(0.25)
    subprocess.run(
        ["pkill", "-KILL", "-x", "antigravity"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    time.sleep(0.4)


def launch_app() -> bool:
    if shutil.which("gtk-launch") and DESKTOP_FILE.exists():
        cmd = ["gtk-launch", "antigravity"]
    elif APP_BIN.exists():
        cmd = [str(APP_BIN), "--proxy-server=http://127.0.0.1:2080"]
    else:
        return False
    subprocess.Popen(
        cmd,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        stdin=subprocess.DEVNULL,
        start_new_session=True,
    )
    return True


def find_backup_by_username(username: str) -> str | None:
    if not username:
        return None
    for item in list_backups():
        if item["username"] == username:
            return item["name"]
    return None


def backup_current(target_name: str = "") -> tuple[bool, str]:
    ensure_backup_root()
    username, is_gcp_tos, tok_present = get_current_account()
    if not tok_present and not username:
        return False, "No active account is logged in."

    if not target_name:
        existing = find_backup_by_username(username)
        if existing:
            target_name = existing
        elif username:
            target_name = username
        else:
            target_name = f"account-{datetime.now().strftime('%Y%m%d-%H%M%S')}"
    target_name = sanitize_name(target_name)
    dest = BACKUP_ROOT / target_name
    dest.mkdir(parents=True, exist_ok=True)
    os.chmod(dest, 0o700)

    if tok_present:
        token = read_keyring_token()
        if not token:
            return False, "Failed to read auth token from keyring."
        tok_path = dest / "token"
        fd = os.open(tok_path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "wb") as f:
            f.write(token)
    else:
        (dest / "token").unlink(missing_ok=True)

    if CRED_SCOPE.exists():
        scope_dest = dest / "credential-user-scope"
        shutil.copy2(CRED_SCOPE, scope_dest)
        os.chmod(scope_dest, 0o600)

    meta = {
        "username": username,
        "is_gcp_tos": is_gcp_tos,
        "saved_at": datetime.now().astimezone().isoformat(timespec="seconds"),
    }
    meta_path = dest / "meta.json"
    fd = os.open(meta_path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump(meta, f, indent=2)

    return True, f"Backed up '{target_name}'."


def do_logout(backup_name: str = "") -> tuple[bool, str]:
    username, _, tok_present = get_current_account()
    if tok_present or username:
        ok, msg = backup_current(backup_name)
        if not ok:
            return False, msg

    stop_app()
    clear_keyring_token()

    data = read_app_storage()
    if data:
        data.pop("agy.onboarding.lastLoginUsername", None)
        data.pop("agy.onboarding.lastLoginIsGcpTos", None)
        write_app_storage_atomic(data)

    CRED_SCOPE.unlink(missing_ok=True)
    return True, "Current account backed up & logged out. Open Antigravity now to sign in."


def do_switch(target_name: str) -> tuple[bool, str]:
    src = BACKUP_ROOT / sanitize_name(target_name)
    if not src.is_dir():
        return False, f"Backup '{target_name}' not found."

    username, _, tok_present = get_current_account()
    if tok_present or username:
        ok, msg = backup_current("")
        if not ok:
            return False, msg

    stop_app()

    tok_file = src / "token"
    if tok_file.exists() and tok_file.stat().st_size > 0:
        if not store_keyring_token(tok_file.read_bytes()):
            return False, "Failed to store token into keyring."
    else:
        clear_keyring_token()

    meta_file = src / "meta.json"
    if meta_file.exists() and APP_STORAGE.exists():
        meta = json.loads(meta_file.read_text(encoding="utf-8"))
        restored_user = meta.get("username", "")
        restored_tos = meta.get("is_gcp_tos", "false")
        data = read_app_storage()
        if restored_user:
            data["agy.onboarding.lastLoginUsername"] = restored_user
            data["agy.onboarding.lastLoginIsGcpTos"] = restored_tos
        else:
            data.pop("agy.onboarding.lastLoginUsername", None)
            data.pop("agy.onboarding.lastLoginIsGcpTos", None)
        write_app_storage_atomic(data)

    scope_file = src / "credential-user-scope"
    if scope_file.exists():
        CRED_SCOPE.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(scope_file, CRED_SCOPE)
        os.chmod(CRED_SCOPE, 0o600)

    return True, f"Switched to '{target_name}' (previous account backed up). Open Antigravity now."


def export_accounts_to_desktop(selected_backups: list[dict]) -> tuple[bool, str]:
    if not selected_backups:
        return False, "No accounts selected to back up."

    DESKTOP_DIR.mkdir(parents=True, exist_ok=True)
    zip_name = f"agy-accounts-backup-{datetime.now().strftime('%Y%m%d-%H%M%S')}.zip"
    zip_path = DESKTOP_DIR / zip_name

    allowed_files = ("meta.json", "token", "credential-user-scope")
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for item in selected_backups:
            acc_dir = item["path"]
            for fname in allowed_files:
                fpath = acc_dir / fname
                if fpath.is_file():
                    zf.write(fpath, arcname=f"{item['name']}/{fname}")

    os.chmod(zip_path, 0o600)
    return True, f"Backed up {len(selected_backups)} account(s) to ~/Desktop/{zip_name}."


def export_all_to_desktop() -> tuple[bool, str]:
    username, _, tok_present = get_current_account()
    if username and tok_present:
        backup_current()

    backups = list_backups()
    if not backups:
        return False, "No accounts to back up."
    return export_accounts_to_desktop(backups)


def list_desktop_zips() -> list[Path]:
    if not DESKTOP_DIR.is_dir():
        return []
    zips = [p for p in DESKTOP_DIR.iterdir() if p.is_file() and p.suffix.lower() == ".zip"]
    zips.sort(key=lambda p: p.stat().st_mtime, reverse=True)
    return zips


def restore_from_zip(zip_path: Path) -> tuple[bool, str]:
    if not zip_path.is_file():
        return False, f"File not found: {zip_path.name}"

    allowed_files = {"meta.json", "token", "credential-user-scope"}
    grouped: dict[str, dict[str, bytes]] = {}

    try:
        with zipfile.ZipFile(zip_path, "r") as zf:
            for info in zf.infolist():
                if info.is_dir():
                    continue
                raw_path = info.filename
                if raw_path.startswith("/") or ".." in Path(raw_path).parts:
                    continue
                parts = Path(raw_path).parts
                if len(parts) != 2:
                    continue
                acc_name, fname = parts
                if fname not in allowed_files:
                    continue
                grouped.setdefault(acc_name, {})[fname] = zf.read(info)
    except zipfile.BadZipFile:
        return False, f"'{zip_path.name}' is not a valid zip file."

    valid_accounts = {
        k: v for k, v in grouped.items() if "meta.json" in v or "token" in v
    }
    if not valid_accounts:
        return False, f"No account backups found in '{zip_path.name}'."

    ensure_backup_root()
    added = 0
    skipped = 0

    for raw_name, files in valid_accounts.items():
        name = sanitize_name(raw_name)
        existing_by_email = None
        if "meta.json" in files:
            try:
                meta = json.loads(files["meta.json"].decode("utf-8"))
                existing_by_email = find_backup_by_username(str(meta.get("username") or ""))
            except Exception:
                pass

        if (BACKUP_ROOT / name).exists() or existing_by_email is not None:
            skipped += 1
            continue

        dest = BACKUP_ROOT / name
        dest.mkdir(parents=True, exist_ok=True)
        os.chmod(dest, 0o700)
        for fname, content in files.items():
            fpath = dest / fname
            fd = os.open(fpath, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "wb") as f:
                f.write(content)
        added += 1

    if added == 0:
        return True, f"All {skipped} account(s) in '{zip_path.name}' already exist (nothing deleted)."
    if skipped > 0:
        return True, f"Restored {added} account(s) from '{zip_path.name}' ({skipped} already existed)."
    return True, f"Restored {added} account(s) from '{zip_path.name}'."


def safe_addstr(win, y: int, x: int, text: str, attr: int = 0) -> None:
    h, w = win.getmaxyx()
    if y < 0 or y >= h or x >= w:
        return
    avail = w - x - 1
    if avail <= 0:
        return
    try:
        win.addnstr(y, x, text, avail, attr)
    except curses.error:
        pass


def draw_confirm_modal(stdscr, title: str, message: str, default_yes: bool = True) -> bool:
    h, w = stdscr.getmaxyx()
    mw = min(max(len(message) + 6, len(title) + 6, 42), max(24, w - 4))
    mh = 7
    my = max(0, (h - mh) // 2)
    mx = max(0, (w - mw) // 2)

    win = curses.newwin(mh, mw, my, mx)
    win.keypad(True)
    choice = 0 if default_yes else 1  # 0 = Yes, 1 = No

    while True:
        win.erase()
        win.box()
        safe_addstr(win, 0, 2, f" {title} ", curses.A_BOLD | curses.color_pair(1))
        safe_addstr(win, 2, 3, message[: mw - 6])

        yes_attr = curses.A_REVERSE | curses.A_BOLD if choice == 0 else curses.A_NORMAL
        no_attr = curses.A_REVERSE | curses.A_BOLD if choice == 1 else curses.A_NORMAL
        btn_y = 4
        yes_x = mw // 2 - 10
        no_x = mw // 2 + 2
        safe_addstr(win, btn_y, yes_x, " [ Yes ] ", yes_attr | curses.color_pair(2))
        safe_addstr(win, btn_y, no_x, " [ No ] ", no_attr | curses.color_pair(3))
        win.refresh()

        ch = win.getch()
        if ch in (curses.KEY_LEFT, curses.KEY_RIGHT, 9, ord("h"), ord("l")):
            choice = 1 - choice
        elif ch in (ord("y"), ord("Y")):
            return True
        elif ch in (ord("n"), ord("N"), 27):
            return False
        elif ch in (10, 13, curses.KEY_ENTER):
            return choice == 0


def draw_input_modal(stdscr, title: str, prompt: str, initial: str = "") -> str | None:
    h, w = stdscr.getmaxyx()
    mw = min(max(len(prompt) + 6, len(title) + 6, 52), max(28, w - 4))
    mh = 8
    my = max(0, (h - mh) // 2)
    mx = max(0, (w - mw) // 2)

    win = curses.newwin(mh, mw, my, mx)
    win.keypad(True)
    buf = list(initial)
    curses.curs_set(1)

    try:
        while True:
            win.erase()
            win.box()
            safe_addstr(win, 0, 2, f" {title} ", curses.A_BOLD | curses.color_pair(1))
            safe_addstr(win, 2, 3, prompt[: mw - 6])
            field_w = mw - 6
            text = "".join(buf)
            display = text[-field_w:] if len(text) > field_w else text
            safe_addstr(win, 4, 3, " " * field_w, curses.A_UNDERLINE)
            safe_addstr(win, 4, 3, display, curses.A_UNDERLINE | curses.A_BOLD)
            safe_addstr(win, 6, 3, "Enter: Confirm   Esc: Cancel", curses.color_pair(5))
            win.move(4, min(3 + len(display), mw - 3))
            win.refresh()

            ch = win.getch()
            if ch == 27:
                return None
            elif ch in (10, 13, curses.KEY_ENTER):
                return "".join(buf).strip()
            elif ch in (curses.KEY_BACKSPACE, 127, 8):
                if buf:
                    buf.pop()
            elif 32 <= ch <= 126:
                buf.append(chr(ch))
    finally:
        curses.curs_set(0)


def draw_backup_picker_modal(stdscr, backups: list[dict], active_username: str) -> list[dict] | None:
    h, w = stdscr.getmaxyx()
    mw = min(max(68, w - 8), max(36, w - 4))
    max_visible = min(len(backups), max(3, h - 10))
    mh = max_visible + 6
    my = max(0, (h - mh) // 2)
    mx = max(0, (w - mw) // 2)

    win = curses.newwin(mh, mw, my, mx)
    win.keypad(True)
    checked = [False] * len(backups)
    idx = 0
    warn_msg = ""

    while True:
        win.erase()
        win.box()
        safe_addstr(win, 0, 2, " Backup Accounts to Desktop Zip ", curses.A_BOLD | curses.color_pair(1))
        sel_count = sum(1 for c in checked if c)
        if warn_msg:
            safe_addstr(win, 1, 2, warn_msg[: mw - 4], curses.color_pair(3) | curses.A_BOLD)
        else:
            subtitle = f"Select accounts to include ({sel_count}/{len(backups)} selected):"
            safe_addstr(win, 1, 2, subtitle[: mw - 4], curses.color_pair(5))

        scroll = 0
        if idx >= max_visible:
            scroll = idx - max_visible + 1
        for row_i, item in enumerate(backups[scroll : scroll + max_visible]):
            actual = scroll + row_i
            is_sel = actual == idx
            is_chk = checked[actual]
            is_active = bool(active_username and item["username"] == active_username)
            mark = "[x]" if is_chk else "[ ]"
            pointer = ">" if is_sel else " "
            email_extra = f" [{item['username']}]" if item["username"] and item["username"] != item["name"] else ""
            active_tag = " [ACTIVE]" if is_active else ""
            saved_short = item["saved_at"][:16].replace("T", " ") if item["saved_at"] else ""
            label = f" {pointer} {mark} {actual + 1:>2}) {item['name']}{email_extra}{active_tag}"
            if saved_short and mw >= 56:
                meta_str = f"({saved_short})"
                pad_w = max(20, mw - len(meta_str) - 5)
                if len(label) > pad_w:
                    label = label[: pad_w - 1] + "~"
                line = f"{label:<{pad_w}} {meta_str}"
            else:
                line = label

            if is_sel:
                col = curses.color_pair(2) if is_chk else curses.color_pair(1)
                attr = curses.A_REVERSE | curses.A_BOLD | col
            elif is_chk:
                attr = (curses.A_BOLD | curses.color_pair(2)) if is_active else curses.color_pair(5)
            else:
                attr = curses.A_DIM | curses.color_pair(5)
            safe_addstr(win, 3 + row_i, 2, line, attr)

        safe_addstr(
            win,
            mh - 2,
            2,
            "Space: Toggle   a: All/None   Up/Down: Move   Enter: Backup   Esc: Cancel",
            curses.color_pair(5),
        )
        win.refresh()

        ch = win.getch()
        if ch in (27, ord("q"), ord("Q")):
            return None
        elif ch in (curses.KEY_UP, ord("k")):
            idx = (idx - 1) % len(backups)
            warn_msg = ""
        elif ch in (curses.KEY_DOWN, ord("j")):
            idx = (idx + 1) % len(backups)
            warn_msg = ""
        elif ch in (ord(" "), ord("x"), ord("X")):
            checked[idx] = not checked[idx]
            warn_msg = ""
        elif ch in (ord("a"), ord("A")):
            target_state = not all(checked)
            checked = [target_state] * len(backups)
            warn_msg = ""
        elif ch in (10, 13, curses.KEY_ENTER):
            chosen = [backups[i] for i, c in enumerate(checked) if c]
            if not chosen:
                warn_msg = "Select at least one account (Space to toggle, Esc to cancel)."
            else:
                return chosen


def draw_zip_picker_modal(stdscr, zip_files: list[Path]) -> Path | None:
    h, w = stdscr.getmaxyx()
    mw = min(max(62, w - 8), max(34, w - 4))
    max_visible = min(len(zip_files), max(3, h - 10))
    mh = max_visible + 6
    my = max(0, (h - mh) // 2)
    mx = max(0, (w - mw) // 2)

    win = curses.newwin(mh, mw, my, mx)
    win.keypad(True)
    idx = 0

    while True:
        win.erase()
        win.box()
        safe_addstr(win, 0, 2, " Restore from Desktop Zip ", curses.A_BOLD | curses.color_pair(1))
        safe_addstr(win, 1, 2, "Select a zip file (existing accounts are kept):", curses.color_pair(5))

        scroll = 0
        if idx >= max_visible:
            scroll = idx - max_visible + 1
        for row_i, zp in enumerate(zip_files[scroll : scroll + max_visible]):
            actual = scroll + row_i
            st = zp.stat()
            mtime = datetime.fromtimestamp(st.st_mtime).strftime("%Y-%m-%d %H:%M")
            size_kb = max(1, st.st_size // 1024)
            label = f" {'>' if actual == idx else ' '} {zp.name}"
            meta_str = f"({size_kb} KB, {mtime})"
            line = f"{label:<{max(20, mw - len(meta_str) - 5)}} {meta_str}"
            attr = curses.A_REVERSE | curses.A_BOLD | curses.color_pair(1) if actual == idx else curses.color_pair(5)
            safe_addstr(win, 3 + row_i, 2, line, attr)

        safe_addstr(win, mh - 2, 2, "Up/Down: Select   Enter: Restore   Esc: Cancel", curses.color_pair(5))
        win.refresh()

        ch = win.getch()
        if ch in (27, ord("q"), ord("Q")):
            return None
        elif ch in (curses.KEY_UP, ord("k")):
            idx = (idx - 1) % len(zip_files)
        elif ch in (curses.KEY_DOWN, ord("j")):
            idx = (idx + 1) % len(zip_files)
        elif ch in (10, 13, curses.KEY_ENTER):
            return zip_files[idx]


def run_tui(stdscr) -> str | None:
    curses.curs_set(0)
    curses.use_default_colors()
    curses.init_pair(1, curses.COLOR_CYAN, -1)
    curses.init_pair(2, curses.COLOR_GREEN, -1)
    curses.init_pair(3, curses.COLOR_RED, -1)
    curses.init_pair(4, curses.COLOR_YELLOW, -1)
    curses.init_pair(5, curses.COLOR_WHITE, -1)

    stdscr.keypad(True)
    stdscr.timeout(2000)
    selected_idx = 0
    action_idx = 0
    status_msg = "Use Up/Down to select account, Left/Right to pick action, Enter to run."
    status_ok = True

    while True:
        username, _, tok_present = get_current_account()
        if username and tok_present and find_backup_by_username(username) is None:
            backup_current()

        backups = list_backups()
        if backups:
            selected_idx = max(0, min(selected_idx, len(backups) - 1))
        else:
            selected_idx = 0

        running = is_app_running()

        stdscr.erase()
        h, w = stdscr.getmaxyx()

        # Header
        safe_addstr(stdscr, 0, 2, "Antigravity Account Manager", curses.A_BOLD | curses.color_pair(1))
        safe_addstr(stdscr, 1, 2, "-" * max(10, w - 4), curses.color_pair(5))

        if username:
            auth_label = "authenticated" if tok_present else "no keyring token"
            auth_color = curses.color_pair(2) if tok_present else curses.color_pair(4)
            safe_addstr(stdscr, 2, 2, "Active Account : ", curses.A_BOLD)
            safe_addstr(stdscr, 2, 19, username, curses.A_BOLD | curses.color_pair(2))
            safe_addstr(stdscr, 2, 20 + len(username), f"({auth_label})", auth_color)
        elif tok_present:
            safe_addstr(stdscr, 2, 2, "Active Account : (token present, unknown email)", curses.color_pair(4))
        else:
            safe_addstr(stdscr, 2, 2, "Active Account : Not logged in", curses.color_pair(4))

        state_txt = "Running" if running else "Stopped"
        state_col = curses.color_pair(2) if running else curses.color_pair(5)
        safe_addstr(stdscr, 3, 2, "App State      : ", curses.A_BOLD)
        safe_addstr(stdscr, 3, 19, state_txt, state_col)

        # Action Bar (Left / Right)
        safe_addstr(stdscr, 5, 2, "Actions:", curses.A_BOLD | curses.color_pair(1))
        ax = 11
        for i, act in enumerate(ACTIONS):
            label = f" {act} "
            if i == action_idx:
                attr = curses.A_REVERSE | curses.A_BOLD | curses.color_pair(1)
            else:
                attr = curses.color_pair(5)
            if ax + len(label) + 2 < w:
                safe_addstr(stdscr, 5, ax, f"[{label}]", attr)
                ax += len(label) + 3

        # Backup List (Up / Down) — hidden when focused on Backup or Restore
        current_action = ACTIONS[action_idx] if 0 <= action_idx < len(ACTIONS) else ""
        hide_accounts = current_action in ("Backup", "Restore")
        list_top = 7
        if hide_accounts:
            hint = (
                "Press Enter to select accounts to export to a Desktop zip."
                if current_action == "Backup"
                else "Press Enter to choose a Desktop backup zip to restore."
            )
            safe_addstr(stdscr, list_top, 2, hint, curses.color_pair(5))
        else:
            safe_addstr(stdscr, list_top, 2, f"Backup Accounts ({len(backups)}):", curses.A_BOLD | curses.color_pair(1))
            list_start_y = list_top + 1
            max_rows = max(1, h - list_start_y - 4)

            if not backups:
                safe_addstr(stdscr, list_start_y + 1, 4, "(No backup accounts yet. Select 'New Account' to save current and add a new one.)", curses.color_pair(4))
            else:
                scroll_offset = 0
                if selected_idx >= max_rows:
                    scroll_offset = selected_idx - max_rows + 1
                visible = backups[scroll_offset : scroll_offset + max_rows]

                for row_i, item in enumerate(visible):
                    actual_idx = scroll_offset + row_i
                    y = list_start_y + row_i
                    is_sel = actual_idx == selected_idx
                    is_active = bool(username and item["username"] == username)
                    marker = "*" if is_active else " "
                    pointer = ">" if is_sel else " "
                    saved_short = item["saved_at"][:16].replace("T", " ") if item["saved_at"] else ""
                    email_extra = f" [{item['username']}]" if item["username"] and item["username"] != item["name"] else ""
                    active_tag = " [ACTIVE]" if is_active else ""
                    line = f" {pointer} {marker} {actual_idx + 1:>2}) {item['name']}{email_extra}{active_tag}"
                    if saved_short:
                        line = f"{line:<54} ({saved_short})"

                    if is_sel:
                        attr = curses.A_REVERSE | curses.A_BOLD | (curses.color_pair(2) if is_active else curses.color_pair(1))
                    elif is_active:
                        attr = curses.A_BOLD | curses.color_pair(2)
                    else:
                        attr = curses.color_pair(5)
                    safe_addstr(stdscr, y, 2, line, attr)

        # Footer & Status
        safe_addstr(stdscr, h - 3, 2, "-" * max(10, w - 4), curses.color_pair(5))
        s_col = curses.color_pair(2) if status_ok else curses.color_pair(3)
        safe_addstr(stdscr, h - 2, 2, status_msg, s_col)
        safe_addstr(
            stdscr,
            h - 1,
            2,
            "Arrows: Navigate   Enter: Run   n: New   b: Backup   o: Restore   r: Rename   d: Delete   q: Quit",
            curses.color_pair(5),
        )
        stdscr.refresh()

        ch = stdscr.getch()

        if ch == curses.ERR:
            continue
        elif ch in (ord("q"), ord("Q"), 27):
            break
        elif ch == curses.KEY_RESIZE:
            continue
        elif ch in (curses.KEY_UP, ord("k")):
            if backups:
                selected_idx = (selected_idx - 1) % len(backups)
        elif ch in (curses.KEY_DOWN, ord("j")):
            if backups:
                selected_idx = (selected_idx + 1) % len(backups)
        elif ch in (curses.KEY_LEFT, ord("h")):
            action_idx = (action_idx - 1) % len(ACTIONS)
        elif ch in (curses.KEY_RIGHT, ord("l"), 9):
            action_idx = (action_idx + 1) % len(ACTIONS)
        else:
            chosen_action = None
            if ch in (10, 13, curses.KEY_ENTER):
                chosen_action = ACTIONS[action_idx]
            elif ch in (ord("n"), ord("N")):
                chosen_action = "New Account"
            elif ch in (ord("b"), ord("B")):
                chosen_action = "Backup"
            elif ch in (ord("o"), ord("O")):
                chosen_action = "Restore"
            elif ch in (ord("r"), ord("R")):
                chosen_action = "Rename"
            elif ch in (ord("d"), ord("D")):
                chosen_action = "Delete"

            if chosen_action == "Quit":
                break

            elif chosen_action == "Switch":
                if not backups:
                    status_msg, status_ok = "No backups available to switch to.", False
                    continue
                target_item = backups[selected_idx]
                target = target_item["name"]
                if username and target_item["username"] == username:
                    status_msg, status_ok = f"'{target}' is already the active account.", False
                    continue
                msg = f"Back up current account & switch to '{target}'?"
                if running:
                    msg += " (Closes Antigravity)"
                if draw_confirm_modal(stdscr, "Switch Account", msg, default_yes=True):
                    ok, status_msg = do_switch(target)
                    status_ok = ok
                    if ok:
                        return status_msg

            elif chosen_action == "New Account":
                msg = "Back up current account and log out?"
                if running:
                    msg += " (Closes Antigravity)"
                if draw_confirm_modal(stdscr, "New Account", msg, default_yes=True):
                    ok, status_msg = do_logout("")
                    status_ok = ok

            elif chosen_action == "Backup":
                if username and tok_present:
                    backup_current()
                backups = list_backups()
                if not backups:
                    status_msg, status_ok = "No accounts to back up.", False
                    continue
                picked_accounts = draw_backup_picker_modal(stdscr, backups, username)
                if picked_accounts is not None:
                    ok, status_msg = export_accounts_to_desktop(picked_accounts)
                    status_ok = ok

            elif chosen_action == "Restore":
                zips = list_desktop_zips()
                if not zips:
                    status_msg, status_ok = "No .zip files found on ~/Desktop.", False
                    continue
                chosen_zip = draw_zip_picker_modal(stdscr, zips)
                if chosen_zip is not None:
                    ok, status_msg = restore_from_zip(chosen_zip)
                    status_ok = ok

            elif chosen_action == "Rename":
                if not backups:
                    status_msg, status_ok = "No backup selected to rename.", False
                    continue
                old_name = backups[selected_idx]["name"]
                new_name = draw_input_modal(stdscr, "Rename Backup", f"New name for '{old_name}':", old_name)
                if new_name:
                    new_clean = sanitize_name(new_name)
                    if new_clean == old_name:
                        status_msg, status_ok = "Name unchanged.", True
                    elif (BACKUP_ROOT / new_clean).exists():
                        status_msg, status_ok = f"Backup '{new_clean}' already exists.", False
                    else:
                        (BACKUP_ROOT / old_name).rename(BACKUP_ROOT / new_clean)
                        status_msg, status_ok = f"Renamed '{old_name}' -> '{new_clean}'.", True

            elif chosen_action == "Delete":
                if not backups:
                    status_msg, status_ok = "No backup selected to delete.", False
                    continue
                target = backups[selected_idx]["name"]
                if draw_confirm_modal(stdscr, "Delete Backup", f"Delete backup '{target}' permanently?", default_yes=False):
                    shutil.rmtree(BACKUP_ROOT / target)
                    status_msg, status_ok = f"Deleted backup '{target}'.", True


def main() -> None:
    locale.setlocale(locale.LC_ALL, "")
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    exit_msg = curses.wrapper(run_tui)
    if exit_msg:
        print(exit_msg)


if __name__ == "__main__":
    main()
