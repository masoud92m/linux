use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Resolves and manages the PM2/PM3 home directory layout (`~/.pm2` by default).
///
/// Resolution priority:
/// 1. `PM3_HOME` (when explicitly isolating pm3)
/// 2. `PM2_HOME` (standard PM2 custom home)
/// 3. `$HOME/.pm2` (100% drop-in compatible with existing PM2 files)
#[derive(Debug, Clone)]
pub struct PmPaths {
    pub home: PathBuf,
    pub logs_dir: PathBuf,
    pub pids_dir: PathBuf,
    pub modules_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub dump_file: PathBuf,
    pub dump_bak_file: PathBuf,
    pub module_conf_file: PathBuf,
    pub touch_file: PathBuf,
    // PM3 daemon endpoints (coexist cleanly inside ~/.pm2 without clobbering active Node PM2 sockets)
    pub daemon_sock: PathBuf,
    pub pub_sock: PathBuf,
    pub daemon_pid_file: PathBuf,
    pub daemon_log_file: PathBuf,
    // Legacy PM2 daemon files for inspection, log viewing, and seamless takeover
    pub pm2_pid_file: PathBuf,
    pub pm2_log_file: PathBuf,
    pub pm2_rpc_sock: PathBuf,
    pub pm2_pub_sock: PathBuf,
}

impl PmPaths {
    pub fn resolve() -> Self {
        let home = if let Ok(p) = env::var("PM3_HOME") {
            if !p.trim().is_empty() {
                PathBuf::from(p)
            } else {
                Self::default_pm2_home()
            }
        } else {
            Self::default_pm2_home()
        };
        Self::from_home(home)
    }

    fn default_pm2_home() -> PathBuf {
        if let Ok(p) = env::var("PM2_HOME") {
            if !p.trim().is_empty() {
                return PathBuf::from(p);
            }
        }
        if let Ok(h) = env::var("HOME") {
            return PathBuf::from(h).join(".pm2");
        }
        PathBuf::from("/tmp/.pm2")
    }

    pub fn from_home(home: PathBuf) -> Self {
        Self {
            logs_dir: home.join("logs"),
            pids_dir: home.join("pids"),
            modules_dir: home.join("modules"),
            backups_dir: home.join("backups"),
            dump_file: home.join("dump.pm2"),
            dump_bak_file: home.join("dump.pm2.bak"),
            module_conf_file: home.join("module_conf.json"),
            touch_file: home.join("touch"),
            daemon_sock: home.join("pm3.sock"),
            pub_sock: home.join("pm3-pub.sock"),
            daemon_pid_file: home.join("pm3.pid"),
            daemon_log_file: home.join("pm3.log"),
            pm2_pid_file: home.join("pm2.pid"),
            pm2_log_file: home.join("pm2.log"),
            pm2_rpc_sock: home.join("rpc.sock"),
            pm2_pub_sock: home.join("pub.sock"),
            home,
        }
    }

    pub fn ensure_dirs(&self) -> io::Result<()> {
        fs::create_dir_all(&self.home)?;
        fs::create_dir_all(&self.logs_dir)?;
        fs::create_dir_all(&self.pids_dir)?;
        fs::create_dir_all(&self.modules_dir)?;
        fs::create_dir_all(&self.backups_dir)?;
        if !self.module_conf_file.exists() {
            write_atomic(&self.module_conf_file, b"{}\n")?;
        }
        if !self.touch_file.exists() {
            let now_ms = now_epoch_ms().to_string();
            let _ = write_atomic(&self.touch_file, now_ms.as_bytes());
        }
        Ok(())
    }

    /// Standard PM2 stdout log path:
    /// - `merge_logs == true`: `~/.pm2/logs/<safe-name>-out.log`
    /// - `merge_logs == false`: `~/.pm2/logs/<safe-name>-out-<pm_id>.log`
    pub fn default_out_log(&self, name: &str, pm_id: u32, merge_logs: bool) -> PathBuf {
        let safe = sanitize_filename(name);
        if merge_logs {
            self.logs_dir.join(format!("{safe}-out.log"))
        } else {
            self.logs_dir.join(format!("{safe}-out-{pm_id}.log"))
        }
    }

    /// Standard PM2 stderr log path:
    /// - `merge_logs == true`: `~/.pm2/logs/<safe-name>-error.log`
    /// - `merge_logs == false`: `~/.pm2/logs/<safe-name>-error-<pm_id>.log`
    pub fn default_err_log(&self, name: &str, pm_id: u32, merge_logs: bool) -> PathBuf {
        let safe = sanitize_filename(name);
        if merge_logs {
            self.logs_dir.join(format!("{safe}-error.log"))
        } else {
            self.logs_dir.join(format!("{safe}-error-{pm_id}.log"))
        }
    }

    /// Standard PM2 pid path: `~/.pm2/pids/<safe-name>-<pm_id>.pid`
    pub fn default_pid_file(&self, name: &str, pm_id: u32) -> PathBuf {
        let safe = sanitize_filename(name);
        self.pids_dir.join(format!("{safe}-{pm_id}.pid"))
    }
}

pub fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch == '/' || ch == '\\' || ch == '\0' || ch == ':' {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "app".to_string()
    } else {
        out
    }
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Atomically writes `data` to `target` via temporary sibling file + fsync + rename.
pub fn write_atomic(target: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let pid = unsafe { libc::getpid() };
    let tmp_name = format!(
        ".{}.pm3tmp.{}",
        target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("tmp"),
        pid
    );
    let tmp_path = target.with_file_name(tmp_name);
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_path)?;
        f.write_all(data)?;
        let _ = f.sync_all();
    }
    fs::rename(&tmp_path, target)
}
