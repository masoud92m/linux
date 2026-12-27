use crate::config::load_ecosystem_file;
use crate::daemon::rpc_call;
use crate::metrics::is_pid_alive;
use crate::model::{format_bytes, DeployEnvConfig, RpcRequest, RpcResponse};
use crate::paths::{write_atomic, PmPaths};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// ============================================================================
// 1. Ecosystem File Generator (`pm3 init` / `pm3 ecosystem`)
// ============================================================================

pub fn generate_ecosystem_template(mode: &str, dir: &Path) -> Result<PathBuf, String> {
    let (filename, content) = match mode.to_ascii_lowercase().as_str() {
        "simple" => (
            "ecosystem.config.js",
            r#"module.exports = {
  apps: [{
    name: "app1",
    script: "./app.js"
  }]
};
"#,
        ),
        "json" => (
            "ecosystem.config.json",
            r#"{
  "apps": [
    {
      "name": "api",
      "script": "./app.js",
      "instances": 1,
      "autorestart": true,
      "watch": false,
      "max_memory_restart": "256M",
      "env": {
        "NODE_ENV": "development"
      },
      "env_production": {
        "NODE_ENV": "production"
      }
    }
  ]
}
"#,
        ),
        "yaml" | "yml" => (
            "ecosystem.yml",
            r#"apps:
  - name: api
    script: ./app.js
    instances: 1
    autorestart: true
    max_memory_restart: 256M
    env:
      NODE_ENV: development
    env_production:
      NODE_ENV: production
"#,
        ),
        "toml" => (
            "ecosystem.toml",
            r#"[[apps]]
name = "api"
script = "./app"
interpreter = "none"
instances = 1
autorestart = true
max_memory_restart = "256M"

[apps.env]
RUST_LOG = "info"
"#,
        ),
        _ => (
            "ecosystem.config.js",
            r#"module.exports = {
  apps: [{
    name: 'my-service',
    script: 'index.js',
    instances: 1,
    autorestart: true,
    watch: false,
    max_memory_restart: '512M',
    env: {
      NODE_ENV: 'development',
      PORT: 3000
    },
    env_production: {
      NODE_ENV: 'production',
      PORT: 8080
    }
  }],

  deploy: {
    production: {
      user: 'deploy',
      host: 'example.com',
      ref: 'origin/main',
      repo: 'git@github.com:username/repo.git',
      path: '/var/www/my-service',
      'pre-deploy-local': '',
      'post-deploy': 'pm3 reload ecosystem.config.js --env production && pm3 save',
      'pre-setup': ''
    }
  }
};
"#,
        ),
    };

    let target = dir.join(filename);
    if target.exists() {
        return Err(format!("File {} already exists", target.display()));
    }
    write_atomic(&target, content.as_bytes()).map_err(|e| e.to_string())?;
    Ok(target)
}

// ============================================================================
// 2. Startup Service Generator (`systemd` system & `--user`, `openrc`, `launchd`)
// ============================================================================

fn lookup_user_home(user: &str) -> Option<PathBuf> {
    if let Ok(cuser) = std::ffi::CString::new(user) {
        unsafe {
            let pw = libc::getpwnam(cuser.as_ptr());
            if !pw.is_null() && !(*pw).pw_dir.is_null() {
                let s = std::ffi::CStr::from_ptr((*pw).pw_dir)
                    .to_string_lossy()
                    .into_owned();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
    }
    None
}

pub fn setup_startup(
    platform: Option<&str>,
    target_user: Option<&str>,
    home_override: Option<&str>,
    user_mode: bool,
    _paths: &PmPaths,
) -> Result<String, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let user = target_user
        .map(String::from)
        .or_else(|| env::var("SUDO_USER").ok().filter(|s| !s.is_empty()))
        .or_else(|| env::var("USER").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "root".to_string());
    let home_dir = home_override
        .map(PathBuf::from)
        .or_else(|| lookup_user_home(&user))
        .or_else(|| {
            if user == "root" {
                Some(PathBuf::from("/root"))
            } else {
                Some(PathBuf::from(format!("/home/{user}")))
            }
        })
        .unwrap();
    let pm_home_buf = env::var("PM3_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| env::var("PM2_HOME").ok().filter(|s| !s.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir.join(".pm2"));
    let pm_home = pm_home_buf.display();

    let detected = platform
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(detect_init_system);

    match detected.as_str() {
        "launchd" | "darwin" | "macos" => {
            let plist_dir = home_dir.join("Library/LaunchAgents");
            let plist_path = plist_dir.join("io.pm3.daemon.plist");
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>io.pm3.daemon</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>resurrect</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PM2_HOME</key>
    <string>{pm_home}</string>
    <key>PATH</key>
    <string>{path}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
</dict>
</plist>
"#,
                exe = exe.display(),
                path = env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into())
            );
            let _ = fs::create_dir_all(&plist_dir);
            write_atomic(&plist_path, plist.as_bytes()).map_err(|e| e.to_string())?;
            Ok(format!(
                "[PM3] Wrote LaunchAgent {}\nRun: launchctl load -w {}",
                plist_path.display(),
                plist_path.display()
            ))
        }
        "openrc" | "alpine" => {
            let script = format!(
                r#"#!/sbin/openrc-run
name="pm3-{user}"
description="PM3 Rust Process Manager for {user}"
command="{exe}"
command_user="{user}"
export PM2_HOME="{pm_home}"

start() {{
    ebegin "Resurrecting PM3 processes for {user}"
    su - {user} -c "PM2_HOME='{pm_home}' '{exe}' resurrect"
    eend $?
}}

stop() {{
    ebegin "Stopping PM3 daemon for {user}"
    su - {user} -c "PM2_HOME='{pm_home}' '{exe}' kill"
    eend $?
}}
"#,
                exe = exe.display()
            );
            let target = PathBuf::from(format!("/etc/init.d/pm3-{user}"));
            if unsafe { libc::geteuid() } == 0 {
                write_atomic(&target, script.as_bytes()).map_err(|e| e.to_string())?;
                unsafe {
                    if let Ok(cs) = std::ffi::CString::new(target.to_string_lossy().as_bytes()) {
                        libc::chmod(cs.as_ptr(), 0o755);
                    }
                }
                let _ = Command::new("rc-update")
                    .args(["add", &format!("pm3-{user}"), "default"])
                    .status();
                Ok(format!("[PM3] Installed & enabled OpenRC service {}", target.display()))
            } else {
                Ok(format!(
                    "[PM3] To configure OpenRC startup, run with sudo:\n  sudo {} startup openrc -u {user} --hp {}",
                    exe.display(),
                    home_dir.display()
                ))
            }
        }
        _ => {
            // Systemd (supports rootless `--user` unit OR system `/etc/systemd/system/pm3-<user>.service`)
            let path_env =
                env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
            let unit = if user_mode {
                format!(
                    r#"[Unit]
Description=PM3 Rust Process Manager
Documentation=https://github.com/pm3-rs/pm3
After=network.target

[Service]
Type=forking
Environment=PATH={path_env}
Environment=PM2_HOME={pm_home}
PIDFile={pm_home}/pm3.pid
ExecStart={exe} resurrect
ExecReload={exe} reload all
ExecStop={exe} kill
Restart=on-failure

[Install]
WantedBy=default.target
"#,
                    exe = exe.display()
                )
            } else {
                format!(
                    r#"[Unit]
Description=PM3 Rust Process Manager for {user}
After=network.target

[Service]
Type=forking
User={user}
LimitNOFILE=infinity
LimitNPROC=infinity
LimitCORE=infinity
Environment=PATH={path_env}
Environment=HOME={home}
Environment=PM2_HOME={pm_home}
PIDFile={pm_home}/pm3.pid
ExecStart={exe} resurrect
ExecReload={exe} reload all
ExecStop={exe} kill
Restart=on-failure

[Install]
WantedBy=multi-user.target
"#,
                    home = home_dir.display(),
                    exe = exe.display()
                )
            };

            if user_mode {
                let unit_dir = home_dir.join(".config/systemd/user");
                let unit_path = unit_dir.join("pm3.service");
                fs::create_dir_all(&unit_dir).map_err(|e| e.to_string())?;
                write_atomic(&unit_path, unit.as_bytes()).map_err(|e| e.to_string())?;
                let _ = Command::new("systemctl")
                    .args(["--user", "daemon-reload"])
                    .status();
                let _ = Command::new("systemctl")
                    .args(["--user", "enable", "pm3.service"])
                    .status();
                Ok(format!(
                    "[PM3] Installed & enabled rootless systemd user unit: {}\nTip: run `pm3 save` to freeze current process list for boot resurrection.",
                    unit_path.display()
                ))
            } else if unsafe { libc::geteuid() } == 0 {
                let service_name = format!("pm3-{user}.service");
                let unit_path = PathBuf::from("/etc/systemd/system").join(&service_name);
                write_atomic(&unit_path, unit.as_bytes()).map_err(|e| e.to_string())?;
                let _ = Command::new("systemctl").arg("daemon-reload").status();
                let _ = Command::new("systemctl")
                    .args(["enable", &service_name])
                    .status();
                Ok(format!(
                    "[PM3] Installed & enabled systemd unit: {}\nRemember to run `pm3 save` as {user}!",
                    unit_path.display()
                ))
            } else {
                Ok(format!(
                    "[PM3] Choose either rootless user-systemd (no sudo needed):\n  {} startup systemd --user\n\nOr system-wide boot service:\n  sudo env PATH=$PATH {} startup systemd -u {user} --hp {}",
                    exe.display(),
                    exe.display(),
                    home_dir.display()
                ))
            }
        }
    }
}

pub fn remove_startup(user_mode: bool, target_user: Option<&str>) -> Result<String, String> {
    let user = target_user
        .map(String::from)
        .or_else(|| env::var("SUDO_USER").ok())
        .or_else(|| env::var("USER").ok())
        .unwrap_or_else(|| "root".to_string());
    if user_mode {
        let home = env::var("HOME").unwrap_or_default();
        let unit = PathBuf::from(home).join(".config/systemd/user/pm3.service");
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "pm3.service"])
            .status();
        let _ = fs::remove_file(&unit);
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        return Ok(format!("[PM3] Removed user startup unit {}", unit.display()));
    }
    let service_name = format!("pm3-{user}.service");
    let sys_path = PathBuf::from("/etc/systemd/system").join(&service_name);
    if unsafe { libc::geteuid() } == 0 {
        let _ = Command::new("systemctl")
            .args(["disable", &service_name])
            .status();
        let _ = fs::remove_file(&sys_path);
        let _ = Command::new("systemctl").arg("daemon-reload").status();
        Ok(format!("[PM3] Removed {}", sys_path.display()))
    } else {
        Ok(format!(
            "Run with sudo to remove system unit {}, or pass `--user` for user unit.",
            sys_path.display()
        ))
    }
}

fn detect_init_system() -> String {
    if cfg!(target_os = "macos") {
        "launchd".to_string()
    } else if Path::new("/run/systemd/system").exists() {
        "systemd".to_string()
    } else if Path::new("/sbin/openrc-run").exists() {
        "openrc".to_string()
    } else {
        "systemd".to_string()
    }
}

/// Generates `/etc/logrotate.d/pm3` rule or prints instructions.
pub fn generate_system_logrotate(paths: &PmPaths) -> Result<String, String> {
    let conf = format!(
        r#"{}/*.log {}/pm3.log {}/pm2.log {{
    su {} {}
    rotate 12
    weekly
    missingok
    notifempty
    compress
    delaycompress
    copytruncate
    create 0640 {} {}
}}
"#,
        paths.logs_dir.display(),
        paths.home.display(),
        paths.home.display(),
        env::var("USER").unwrap_or_else(|_| "root".into()),
        env::var("USER").unwrap_or_else(|_| "root".into()),
        env::var("USER").unwrap_or_else(|_| "root".into()),
        env::var("USER").unwrap_or_else(|_| "root".into()),
    );
    let target = Path::new("/etc/logrotate.d/pm3");
    if unsafe { libc::geteuid() } == 0 {
        write_atomic(target, conf.as_bytes()).map_err(|e| e.to_string())?;
        Ok(format!("[PM3] Installed system logrotate rule at {}", target.display()))
    } else {
        Ok(format!(
            "[PM3] Note: PM3 already includes a built-in zero-RAM log rotator configured via `~/.pm2/module_conf.json` (`pm3 set pm2-logrotate:max_size 10M`).\nIf you also want `/etc/logrotate.d/pm3`, run with sudo or write:\n\n{conf}"
        ))
    }
}

// ============================================================================
// 3. PM2-Compatible SSH + Git Deployment Engine (`pm3 deploy`)
// ============================================================================

pub fn execute_deploy(
    config_path: &Path,
    env_name: &str,
    action: &str,
    extra_args: &[String],
) -> Result<(), String> {
    let eco = load_ecosystem_file(config_path)?;
    let cfg = eco.deploy.get(env_name).ok_or_else(|| {
        format!(
            "Deploy environment '{env_name}' not found in {}",
            config_path.display()
        )
    })?;
    if cfg.hosts.is_empty() || cfg.path.is_empty() {
        return Err(format!(
            "Deploy environment '{env_name}' requires 'host' and 'path'"
        ));
    }

    if let Some(ref local_cmd) = cfg.pre_deploy_local {
        if !local_cmd.trim().is_empty() && (action == "update" || action.is_empty()) {
            println!("--> Executing pre-deploy-local: {local_cmd}");
            let st = Command::new("/bin/sh")
                .args(["-c", local_cmd])
                .status()
                .map_err(|e| e.to_string())?;
            if !st.success() {
                return Err("pre-deploy-local failed".to_string());
            }
        }
    }

    for host in &cfg.hosts {
        let remote_cmd = build_remote_deploy_script(cfg, action, extra_args)?;
        println!("--> Deploying '{action}' to {}@{host}:{}", cfg.user, cfg.path);
        run_ssh_command(cfg, host, &remote_cmd)?;
    }
    println!("--> Deploy '{action}' completed on environment '{env_name}'");
    Ok(())
}

fn build_remote_deploy_script(
    cfg: &DeployEnvConfig,
    action: &str,
    extra: &[String],
) -> Result<String, String> {
    let base = &cfg.path;
    let env_exports: String = cfg
        .env
        .iter()
        .map(|(k, v)| format!("export {k}='{}'; ", v.replace('\'', "'\\''")))
        .collect();

    let script = match action {
        "setup" => {
            let pre = cfg.pre_setup.as_deref().unwrap_or("true");
            let post = cfg.post_setup.as_deref().unwrap_or("true");
            format!(
                "set -e; {env_exports}{pre}; mkdir -p '{base}/source' '{base}/shared'; if [ ! -d '{base}/source/.git' ]; then git clone '{repo}' '{base}/source'; fi; ln -sfn '{base}/source' '{base}/current'; cd '{base}/current' && {post}",
                repo = cfg.repo
            )
        }
        "" | "update" => {
            let pre = cfg.pre_deploy.as_deref().unwrap_or("true");
            let post = cfg.post_deploy.as_deref().unwrap_or("true");
            format!(
                "set -e; {env_exports}cd '{base}/source' || cd '{base}'; git rev-parse HEAD > '{base}/.prev_rev' 2>/dev/null || true; {pre}; git fetch --all; git reset --hard '{git_ref}'; ln -sfn '{base}/source' '{base}/current' 2>/dev/null || true; cd '{base}/current' 2>/dev/null || cd '{base}'; {post}",
                git_ref = cfg.git_ref
            )
        }
        "curr" | "current" => format!("cd '{base}/current' && git rev-parse HEAD"),
        "prev" | "previous" => format!("cat '{base}/.prev_rev'"),
        "revert" => {
            let post = cfg.post_deploy.as_deref().unwrap_or("true");
            format!(
                "set -e; {env_exports}REV=$(cat '{base}/.prev_rev'); cd '{base}/source' && git reset --hard \"$REV\"; cd '{base}/current' && {post}"
            )
        }
        "list" => format!("cd '{base}/source' && git log -n 10 --oneline"),
        "exec" => {
            let cmd = extra.join(" ");
            format!("set -e; {env_exports}cd '{base}/current' && {cmd}")
        }
        other => return Err(format!("Unknown deploy action '{other}'")),
    };
    Ok(script)
}

fn run_ssh_command(cfg: &DeployEnvConfig, host: &str, remote_script: &str) -> Result<(), String> {
    let mut cmd = Command::new("ssh");
    if let Some(port) = cfg.port {
        cmd.args(["-p", &port.to_string()]);
    }
    if let Some(ref key) = cfg.key {
        cmd.args(["-i", key]);
    }
    for opt in &cfg.ssh_options {
        cmd.args(["-o", opt]);
    }
    let dest = if cfg.user.is_empty() {
        host.to_string()
    } else {
        format!("{}@{host}", cfg.user)
    };
    cmd.arg(dest).arg(remote_script);
    let status = cmd
        .status()
        .map_err(|e| format!("Failed invoking ssh: {e}"))?;
    if !status.success() {
        return Err(format!("Remote SSH command failed on {host}"));
    }
    Ok(())
}

// ============================================================================
// 4. Seamless PM2 Migration (`pm3 takeover`) & Diagnostic Report (`pm3 report`)
// ============================================================================

pub fn takeover_from_pm2(paths: &PmPaths, stop_pm2: bool) -> Result<String, String> {
    let pm2_pid = fs::read_to_string(&paths.pm2_pid_file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&pid| is_pid_alive(pid));

    if let Some(pid) = pm2_pid {
        if stop_pm2 {
            println!("[PM3] Detected running Node PM2 daemon (PID {pid}); saving & stopping PM2...");
            let _ = Command::new("pm2").arg("save").status();
            if Command::new("pm2").arg("kill").status().is_err() {
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
            }
        } else {
            println!(
                "[PM3] Note: Node PM2 daemon (PID {pid}) is still running. Pass `--kill-pm2` to stop PM2 before resurrecting."
            );
        }
    }

    match rpc_call(paths, &RpcRequest::Resurrect { path: None }, true)? {
        RpcResponse::Ok { message, procs, .. } => {
            crate::tui::print_proc_table(&procs);
            Ok(format!("[PM3] Takeover complete: {message}"))
        }
        RpcResponse::Error { message } => Err(message),
    }
}

pub fn print_diagnostic_report(paths: &PmPaths) {
    println!("===============================================================================");
    println!("                     PM3 DIAGNOSTIC & COMPATIBILITY REPORT                     ");
    println!("===============================================================================");
    println!("PM3 Version       : {}", env!("CARGO_PKG_VERSION"));
    println!("Home Directory    : {}", paths.home.display());

    let file_size = |p: &Path| {
        fs::metadata(p)
            .map(|m| format!("present ({})", format_bytes(m.len())))
            .unwrap_or_else(|_| "missing".to_string())
    };
    println!("dump.pm2          : {}", file_size(&paths.dump_file));
    println!("dump.pm2.bak      : {}", file_size(&paths.dump_bak_file));
    println!("module_conf.json  : {}", file_size(&paths.module_conf_file));
    println!("pm3.log           : {}", file_size(&paths.daemon_log_file));
    println!("legacy pm2.log    : {}", file_size(&paths.pm2_log_file));

    let mut logs_count = 0usize;
    let mut logs_bytes = 0u64;
    if let Ok(rd) = fs::read_dir(&paths.logs_dir) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    logs_count += 1;
                    logs_bytes += m.len();
                }
            }
        }
    }
    println!(
        "Logs Directory    : {} ({logs_count} files, {} total)",
        paths.logs_dir.display(),
        format_bytes(logs_bytes)
    );

    let pm2_alive = fs::read_to_string(&paths.pm2_pid_file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&p| is_pid_alive(p));
    println!(
        "Legacy Node PM2   : {}",
        pm2_alive
            .map(|p| format!("RUNNING (PID {p})"))
            .unwrap_or_else(|| "not running".into())
    );

    match rpc_call(paths, &RpcRequest::DaemonStats, false) {
        Ok(RpcResponse::Ok {
            stats: Some(st), ..
        }) => {
            println!(
                "PM3 Daemon        : ONLINE (PID {}, RSS {}, managed={}, online={})",
                st.daemon_pid,
                format_bytes(st.rss_bytes),
                st.managed_count,
                st.online_count
            );
            println!(
                "Native Logrotate  : enabled={}, max_size={}, retain={}, compress={}",
                st.logrotate_enabled,
                format_bytes(st.logrotate_max_size),
                st.logrotate_retain,
                st.logrotate_compress
            );
        }
        _ => println!("PM3 Daemon        : offline (auto-starts on demand)"),
    }
    println!("===============================================================================");
}

// ============================================================================
// 5. Shell Autocompletion Generator (`bash`, `zsh`, `fish`)
// ============================================================================

pub fn generate_shell_completion(shell: &str) -> Result<String, String> {
    let cmds = "start stop restart reload gracefulReload delete scale reset sendSignal list ls status jlist prettylist describe show env pid id monit logs flush reloadLogs save dump resurrect cleardump backup takeover startup unstartup logrotate deploy init ecosystem serve set get conf unset ping report update kill completion";
    match shell.to_ascii_lowercase().as_str() {
        "fish" => Ok(format!(
            r#"# Fish shell completion for pm3
complete -c pm3 -f
for sub in {cmds}
    complete -c pm3 -n "not __fish_seen_subcommand_from {cmds}" -a $sub
end
complete -c pm3 -s n -l name -d "Process name"
complete -c pm3 -s i -l instances -d "Instance count or max"
complete -c pm3 -l watch -d "Watch files and auto-reload"
complete -c pm3 -l max-memory-restart -d "Auto-restart memory threshold (e.g. 200M)"
complete -c pm3 -l env -d "Environment profile (e.g. production)"
complete -c pm3 -l time -d "Prefix logs with timestamps"
"#
        )),
        "zsh" => Ok(format!(
            r#"#compdef pm3
_pm3() {{
  local -a subcmds
  subcmds=({cmds})
  if (( CURRENT == 2 )); then
    _describe 'pm3 command' subcmds
  else
    _files
  fi
}}
compdef _pm3 pm3
"#
        )),
        "bash" => Ok(format!(
            r#"# Bash completion for pm3
_pm3_completions() {{
  local cur="${{COMP_WORDS[COMP_CWORD]}}"
  if [ "$COMP_CWORD" -eq 1 ]; then
    COMPREPLY=( $(compgen -W "{cmds}" -- "$cur") )
  else
    COMPREPLY=( $(compgen -f -- "$cur") )
  fi
}}
complete -F _pm3_completions pm3
"#
        )),
        other => Err(format!(
            "Unsupported shell '{other}' (expected fish, zsh, or bash)"
        )),
    }
}
