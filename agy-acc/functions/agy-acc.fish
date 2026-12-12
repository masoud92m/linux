function agy-acc --description 'Manage and switch Antigravity accounts (status, backup, new/logout, switch, rename, delete)'
    set -l backup_root "$HOME/.local/share/agy-accounts"
    set -l app_storage "$HOME/.config/Antigravity/app_storage.json"
    set -l cred_scope "$HOME/.config/antigravity/credential-user-scope"

    mkdir -p "$backup_root"
    chmod 700 "$backup_root"

    # Parse optional -y / --yes flag
    set -l auto_yes 0
    set -l args
    for arg in $argv
        switch $arg
            case -y --yes
                set auto_yes 1
            case '*'
                set -a args $arg
        end
    end

    set -l cmd "tui"
    if test (count $args) -gt 0
        set cmd $args[1]
    end

    # Helper: check if Antigravity is running
    function __agy_is_running
        pgrep -x antigravity >/dev/null 2>&1
    end

    # Helper: read current username from app_storage.json
    function __agy_current_user -V app_storage
        if test -f "$app_storage"
            jq -r '.["agy.onboarding.lastLoginUsername"] // empty' "$app_storage" 2>/dev/null
        end
    end

    # Helper: read current isGcpTos flag from app_storage.json
    function __agy_current_gcp_tos -V app_storage
        if test -f "$app_storage"
            jq -r '.["agy.onboarding.lastLoginIsGcpTos"] // "false"' "$app_storage" 2>/dev/null
        else
            echo "false"
        end
    end

    # Helper: check if keyring has an active token
    function __agy_has_token
        secret-tool lookup service gemini username antigravity >/dev/null 2>&1
    end

    # Helper: sanitize account name (no slashes or ..)
    function __agy_sanitize_name
        set -l raw $argv[1]
        string replace -ra '[/\\\\]' '_' -- "$raw" | string replace -ra '^\.\.?$' '_'
    end

    # Helper: list backup names (sorted)
    function __agy_list_backups -V backup_root
        if not test -d "$backup_root"
            return
        end
        for dir in "$backup_root"/*/
            if test -d "$dir"
                basename "$dir"
            end
        end | sort
    end

    # Helper: stop Antigravity if running (asks unless auto_yes=1)
    function __agy_stop_app -V auto_yes
        if not __agy_is_running
            return 0
        end

        if test $auto_yes -eq 0
            read -P "Antigravity is running and needs to close. Close it now? [y/N] " confirm
            if not string match -qi 'y*' -- "$confirm"
                echo "Aborted."
                return 1
            end
        end

        echo "Closing Antigravity..."
        pkill -TERM -x antigravity 2>/dev/null
        for i in (seq 1 20)
            if not __agy_is_running
                return 0
            end
            sleep 0.25
        end

        pkill -KILL -x antigravity 2>/dev/null
        sleep 0.5
        return 0
    end

    # Helper: offer to launch Antigravity
    function __agy_launch_app -V auto_yes
        if test $auto_yes -eq 0
            read -P "Launch Antigravity now? [Y/n] " launch_ans
            if string match -qi 'n*' -- "$launch_ans"
                return 0
            end
        end

        if type -q gtk-launch; and test -f "$HOME/.local/share/applications/antigravity.desktop"
            nohup gtk-launch antigravity >/dev/null 2>&1 &
        else if test -x "$HOME/.Antigravity-x64/antigravity"
            nohup "$HOME/.Antigravity-x64/antigravity" --proxy-server=http://127.0.0.1:2080 >/dev/null 2>&1 &
        else
            echo "Could not find Antigravity launcher."
            return 1
        end
        echo "Antigravity launched."
    end

    # Helper: back up currently logged-in account
    function __agy_backup_current -V backup_root -V app_storage -V cred_scope
        set -l target_name $argv[1]
        set -l current_user (__agy_current_user)

        if not __agy_has_token
            if test -z "$current_user"
                return 2 # Nothing logged in
            end
        end

        if test -z "$target_name"
            if test -n "$current_user"
                set target_name "$current_user"
            else
                set target_name "account-"(date +%Y%m%d-%H%M%S)
            end
        end

        set target_name (__agy_sanitize_name "$target_name")
        set -l dest "$backup_root/$target_name"
        mkdir -p "$dest"
        chmod 700 "$dest"

        if __agy_has_token
            set -l old_umask (umask)
            umask 077
            secret-tool lookup service gemini username antigravity >"$dest/token"
            set -l rc $status
            umask $old_umask
            if test $rc -ne 0; or not test -s "$dest/token"
                echo "Error: failed to read auth token from keyring."
                return 1
            end
            chmod 600 "$dest/token"
        else
            rm -f "$dest/token"
        end

        if test -f "$cred_scope"
            cp -f "$cred_scope" "$dest/credential-user-scope"
            chmod 600 "$dest/credential-user-scope"
        end

        set -l gcp_tos (__agy_current_gcp_tos)
        set -l now_iso (date -Iseconds)
        jq -n \
            --arg username "$current_user" \
            --arg is_gcp_tos "$gcp_tos" \
            --arg saved_at "$now_iso" \
            '{username: $username, is_gcp_tos: $is_gcp_tos, saved_at: $saved_at}' >"$dest/meta.json"
        chmod 600 "$dest/meta.json"

        echo "Backed up account '$target_name' ($current_user)."
        return 0
    end

    switch $cmd
        case tui ui
            set -l py_cmd ""
            for cand in python3 python3.14 python3.13 python3.12 python3.11 python3.10
                if type -q $cand; and $cand -c 'import sys; raise SystemExit(0 if sys.version_info >= (3, 10) else 1)' 2>/dev/null
                    set py_cmd $cand
                    break
                end
            end
            if test -z "$py_cmd"
                echo "Error: Python 3.10+ is required for agy-acc TUI."
                return 1
            end
            $py_cmd "$HOME/.config/fish/functions/_agy_acc_tui.py"
            return $status

        case status ls list
            set -l current_user (__agy_current_user)
            set -l has_tok 0
            if __agy_has_token
                set has_tok 1
            end

            set_color --bold cyan
            echo "Antigravity Account Status"
            set_color normal

            if test -n "$current_user"
                echo -n "  Active account : "
                set_color --bold green
                echo -n "$current_user"
                set_color normal
                if test $has_tok -eq 1
                    echo " (authenticated)"
                else
                    set_color yellow
                    echo " (no keyring token)"
                    set_color normal
                end
            else if test $has_tok -eq 1
                echo "  Active account : (unknown email, keyring token present)"
            else
                set_color yellow
                echo "  Active account : Not logged in"
                set_color normal
            end

            if __agy_is_running
                echo "  App state      : Running"
            else
                echo "  App state      : Stopped"
            end

            if test -n "$current_user"; and test $has_tok -eq 1
                set -l found_current 0
                for name in (__agy_list_backups)
                    set -l meta "$backup_root/$name/meta.json"
                    if test -f "$meta"
                        set -l email (jq -r '.username // empty' "$meta" 2>/dev/null)
                        if test "$email" = "$current_user"
                            set found_current 1
                            break
                        end
                    end
                end
                if test $found_current -eq 0
                    __agy_backup_current "" >/dev/null 2>&1
                end
            end

            echo ""
            set_color --bold cyan
            echo "Backup Accounts ($backup_root)"
            set_color normal

            set -l backups (__agy_list_backups)
            if test (count $backups) -eq 0
                echo "  (none)"
            else
                set -l idx 1
                for name in $backups
                    set -l meta "$backup_root/$name/meta.json"
                    set -l email ""
                    set -l saved ""
                    if test -f "$meta"
                        set email (jq -r '.username // empty' "$meta" 2>/dev/null)
                        set saved (jq -r '.saved_at // empty' "$meta" 2>/dev/null | string sub -l 16 | string replace 'T' ' ')
                    end
                    set -l marker " "
                    if test -n "$current_user"; and test "$email" = "$current_user"
                        set marker "*"
                    end
                    printf "  %s %2d) %-32s" "$marker" $idx "$name"
                    if test -n "$email"; and test "$email" != "$name"
                        printf " [%s]" "$email"
                    end
                    if test "$marker" = "*"
                        set_color --bold green
                        printf " [ACTIVE]"
                        set_color normal
                    end
                    if test -n "$saved"
                        set_color brblack
                        printf "  (%s)" "$saved"
                        set_color normal
                    end
                    echo ""
                    set idx (math $idx + 1)
                end
            end

        case backup save
            set -l name ""
            if test (count $args) -ge 2
                set name $args[2]
            end
            __agy_backup_current "$name"
            set -l rc $status
            if test $rc -eq 2
                echo "No active account is currently logged in."
                return 1
            end
            return $rc

        case new logout add
            set -l backup_name ""
            if test (count $args) -ge 2
                set backup_name $args[2]
            end

            if __agy_has_token; or test -n "(__agy_current_user)"
                __agy_backup_current "$backup_name"; or return 1
            else
                echo "No active account to back up; proceeding to clear state."
            end

            __agy_stop_app; or return 1

            secret-tool clear service gemini username antigravity >/dev/null 2>&1

            if test -f "$app_storage"
                set -l tmp_file (mktemp)
                if jq 'del(.["agy.onboarding.lastLoginUsername"], .["agy.onboarding.lastLoginIsGcpTos"])' "$app_storage" >"$tmp_file"
                    mv "$tmp_file" "$app_storage"
                else
                    rm -f "$tmp_file"
                    echo "Error: failed to update $app_storage"
                    return 1
                end
            end

            rm -f "$cred_scope"
            echo "Logged out of Antigravity (previous account backed up). You can open Antigravity now."

        case switch use sw
            set -l target ""
            if test (count $args) -ge 2
                set target $args[2]
            else
                set -l backups (__agy_list_backups)
                if test (count $backups) -eq 0
                    echo "No backup accounts found."
                    return 1
                end
                agy-acc status
                echo ""
                read -P "Select backup number or name to switch to: " target
                if test -z "$target"
                    echo "Aborted."
                    return 1
                end
            end

            # Allow numeric selection from list
            if string match -qr '^[0-9]+$' -- "$target"
                set -l backups (__agy_list_backups)
                if test "$target" -ge 1 -a "$target" -le (count $backups)
                    set target $backups[$target]
                else
                    echo "Error: invalid selection '$target'."
                    return 1
                end
            end

            set target (__agy_sanitize_name "$target")
            set -l src "$backup_root/$target"
            if not test -d "$src"
                echo "Error: backup '$target' not found."
                return 1
            end

            set -l active_user (__agy_current_user)
            set -l target_user ""
            if test -f "$src/meta.json"
                set target_user (jq -r '.username // empty' "$src/meta.json" 2>/dev/null)
            end
            if test -n "$active_user" -a "$target_user" = "$active_user"
                echo "Account '$target' ($active_user) is already active."
                return 1
            end

            # Back up current account before switching
            if __agy_has_token; or test -n "(__agy_current_user)"
                __agy_backup_current ""; or return 1
            end

            __agy_stop_app; or return 1

            # Restore keyring token
            if test -f "$src/token"; and test -s "$src/token"
                secret-tool store --label="Password for 'antigravity' on 'gemini'" service gemini username antigravity <"$src/token"
                if test $status -ne 0
                    echo "Error: failed to store token into keyring."
                    return 1
                end
            else
                secret-tool clear service gemini username antigravity >/dev/null 2>&1
            end

            # Restore app_storage.json login metadata
            if test -f "$src/meta.json"; and test -f "$app_storage"
                set -l restored_user (jq -r '.username // empty' "$src/meta.json" 2>/dev/null)
                set -l restored_tos (jq -r '.is_gcp_tos // "false"' "$src/meta.json" 2>/dev/null)
                set -l tmp_file (mktemp)
                if test -n "$restored_user"
                    jq --arg u "$restored_user" --arg t "$restored_tos" \
                        '.["agy.onboarding.lastLoginUsername"] = $u | .["agy.onboarding.lastLoginIsGcpTos"] = $t' \
                        "$app_storage" >"$tmp_file"
                else
                    jq 'del(.["agy.onboarding.lastLoginUsername"], .["agy.onboarding.lastLoginIsGcpTos"])' \
                        "$app_storage" >"$tmp_file"
                end
                if test $status -eq 0
                    mv "$tmp_file" "$app_storage"
                else
                    rm -f "$tmp_file"
                    echo "Error: failed to update $app_storage"
                    return 1
                end
            end

            # Restore credential-user-scope if saved
            if test -f "$src/credential-user-scope"
                mkdir -p (dirname "$cred_scope")
                cp -f "$src/credential-user-scope" "$cred_scope"
                chmod 600 "$cred_scope"
            end

            echo "Switched to account '$target' (previous account backed up). You can open Antigravity now."

        case rename mv
            if test (count $args) -lt 3
                echo "Usage: agy-acc rename <old-name> <new-name>"
                return 1
            end
            set -l old_name (__agy_sanitize_name "$args[2]")
            set -l new_name (__agy_sanitize_name "$args[3]")
            if not test -d "$backup_root/$old_name"
                echo "Error: backup '$old_name' not found."
                return 1
            end
            if test -e "$backup_root/$new_name"
                echo "Error: backup '$new_name' already exists."
                return 1
            end
            mv "$backup_root/$old_name" "$backup_root/$new_name"
            echo "Renamed '$old_name' -> '$new_name'."

        case delete rm remove
            if test (count $args) -lt 2
                echo "Usage: agy-acc delete <name>"
                return 1
            end
            set -l target (__agy_sanitize_name "$args[2]")
            if not test -d "$backup_root/$target"
                echo "Error: backup '$target' not found."
                return 1
            end
            if test $auto_yes -eq 0
                read -P "Delete backup '$target'? [y/N] " confirm
                if not string match -qi 'y*' -- "$confirm"
                    echo "Aborted."
                    return 1
                end
            end
            rm -rf "$backup_root/$target"
            echo "Deleted backup '$target'."

        case help -h --help
            echo "Usage: agy-acc [command] [options]"
            echo ""
            echo "Commands:"
            echo "  (no args), tui          Launch interactive terminal UI (default)"
            echo "  status, ls              Show active account and list backups"
            echo "  backup [name]           Back up the current account (defaults to email)"
            echo "  new [backup-name]       Back up current account and log out for a new login"
            echo "  switch [name|number]    Back up current account and switch to a backup"
            echo "  rename <old> <new>      Rename a backup"
            echo "  delete <name>           Delete a backup"
            echo "  help                    Show this help"
            echo ""
            echo "Flags:"
            echo "  -y, --yes               Skip confirmation prompts"

        case '*'
            echo "Unknown command: '$cmd'. Run 'agy-acc help' for usage."
            return 1
    end
end
