use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Process runtime status matching PM2 status names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcStatus {
    Online,
    Stopping,
    Stopped,
    Launching,
    Errored,
    #[serde(rename = "waiting restart")]
    WaitingRestart,
    #[serde(rename = "one-launch-status")]
    OneLaunch,
}

impl ProcStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Launching => "launching",
            Self::Errored => "errored",
            Self::WaitingRestart => "waiting restart",
            Self::OneLaunch => "one-launch-status",
        }
    }

    pub fn from_pm2_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "online" => Self::Online,
            "stopping" => Self::Stopping,
            "stopped" => Self::Stopped,
            "launching" => Self::Launching,
            "errored" => Self::Errored,
            "waiting restart" | "waiting_restart" => Self::WaitingRestart,
            "one-launch-status" => Self::OneLaunch,
            _ => Self::Stopped,
        }
    }
}

/// Execution mode matching PM2 (`fork_mode` or `cluster_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecMode {
    #[serde(rename = "fork_mode", alias = "fork")]
    Fork,
    #[serde(rename = "cluster_mode", alias = "cluster")]
    Cluster,
}

impl ExecMode {
    pub fn as_pm2_str(&self) -> &'static str {
        match self {
            Self::Fork => "fork_mode",
            Self::Cluster => "cluster_mode",
        }
    }

    pub fn short_str(&self) -> &'static str {
        match self {
            Self::Fork => "fork",
            Self::Cluster => "cluster",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "cluster" | "cluster_mode" => Self::Cluster,
            _ => Self::Fork,
        }
    }
}

/// Normalized process specification shared by CLI, Ecosystem files, and `dump.pm2`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSpec {
    pub name: String,
    pub namespace: String,
    pub script: String,
    pub args: Vec<String>,
    pub interpreter: String,
    pub interpreter_args: Vec<String>,
    pub cwd: PathBuf,
    pub exec_mode: ExecMode,
    pub instances: i32, // 1 = single, >1 = N, 0 = max CPUs, <0 = max_cpus + instances
    pub env: BTreeMap<String, String>,
    pub env_profiles: BTreeMap<String, BTreeMap<String, String>>,
    pub filter_env: Vec<String>,
    pub out_log_path: Option<PathBuf>,
    pub err_log_path: Option<PathBuf>,
    pub combined_log_path: Option<PathBuf>,
    pub pid_path: Option<PathBuf>,
    pub merge_logs: bool,
    pub log_date_format: Option<String>,
    pub log_type_json: bool,
    pub disable_logs: bool,
    pub autorestart: bool,
    pub autostart: bool,
    pub max_restarts: u32,
    pub min_uptime_ms: u64,
    pub restart_delay_ms: u64,
    pub exp_backoff_restart_delay_ms: u64,
    pub max_memory_restart: Option<u64>,
    pub cron_restart: Option<String>,
    pub watch: Vec<PathBuf>,
    pub ignore_watch: Vec<String>,
    pub watch_delay_ms: u64,
    pub kill_timeout_ms: u64,
    pub kill_signal: String,
    pub listen_timeout_ms: u64,
    pub wait_ready: bool,
    pub treekill: bool,
    pub instance_var: String,
    pub increment_var: Option<String>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub username: Option<String>,
    pub version: Option<String>,
    pub pre_stop_hook: Option<String>,
    pub post_start_hook: Option<String>,
    /// Preserves unknown PM2 keys (`axm_*`, `vizion`, `km_link`, etc.) for lossless `dump.pm2` round-trip.
    #[serde(default)]
    pub extra_pm2_fields: Map<String, Value>,
    /// Preserves historical counters when resurrected from `dump.pm2`.
    #[serde(default)]
    pub restored_restart_time: Option<u32>,
    #[serde(default)]
    pub restored_created_at: Option<u64>,
    #[serde(default)]
    pub restored_unique_id: Option<String>,
    #[serde(default)]
    pub restored_status: Option<String>,
}

impl Default for AppSpec {
    fn default() -> Self {
        Self {
            name: String::new(),
            namespace: "default".to_string(),
            script: String::new(),
            args: Vec::new(),
            interpreter: "auto".to_string(),
            interpreter_args: Vec::new(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
            exec_mode: ExecMode::Fork,
            instances: 1,
            env: BTreeMap::new(),
            env_profiles: BTreeMap::new(),
            filter_env: Vec::new(),
            out_log_path: None,
            err_log_path: None,
            combined_log_path: None,
            pid_path: None,
            merge_logs: true,
            log_date_format: None,
            log_type_json: false,
            disable_logs: false,
            autorestart: true,
            autostart: true,
            max_restarts: 15,
            min_uptime_ms: 1000,
            restart_delay_ms: 0,
            exp_backoff_restart_delay_ms: 0,
            max_memory_restart: None,
            cron_restart: None,
            watch: Vec::new(),
            ignore_watch: vec![
                "node_modules".to_string(),
                ".git".to_string(),
                "logs".to_string(),
                "*.log".to_string(),
                "target".to_string(),
            ],
            watch_delay_ms: 1000,
            kill_timeout_ms: 1600,
            kill_signal: "SIGINT".to_string(),
            listen_timeout_ms: 3000,
            wait_ready: false,
            treekill: true,
            instance_var: "NODE_APP_INSTANCE".to_string(),
            increment_var: None,
            uid: None,
            gid: None,
            username: None,
            version: None,
            pre_stop_hook: None,
            post_start_hook: None,
            extra_pm2_fields: Map::new(),
            restored_restart_time: None,
            restored_created_at: None,
            restored_unique_id: None,
            restored_status: None,
        }
    }
}

impl AppSpec {
    pub fn resolved_instances(&self, cpu_count: usize) -> usize {
        let cpus = cpu_count.max(1) as i32;
        if self.instances == 0 {
            cpus as usize
        } else if self.instances < 0 {
            (cpus + self.instances).max(1) as usize
        } else {
            self.instances as usize
        }
    }

    pub fn apply_env_profile(&mut self, profile: Option<&str>) {
        if let Some(p) = profile {
            let key = p.strip_prefix("env_").unwrap_or(p);
            if let Some(vars) = self.env_profiles.get(key) {
                for (k, v) in vars {
                    self.env.insert(k.clone(), v.clone());
                }
            }
        }
    }
}

/// PM2 Deploy configuration (`deploy: { production: { ... }, staging: { ... } }`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeployEnvConfig {
    pub user: String,
    pub hosts: Vec<String>,
    pub port: Option<u16>,
    pub git_ref: String,
    pub repo: String,
    pub path: String,
    pub ssh_options: Vec<String>,
    pub key: Option<String>,
    pub pre_setup: Option<String>,
    pub post_setup: Option<String>,
    pub pre_deploy_local: Option<String>,
    pub pre_deploy: Option<String>,
    pub post_deploy: Option<String>,
    pub env: BTreeMap<String, String>,
}

/// Complete Ecosystem configuration (`apps` + `deploy`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EcosystemFile {
    pub apps: Vec<AppSpec>,
    pub deploy: BTreeMap<String, DeployEnvConfig>,
}

/// Live resource metrics for a process (`monit` object in PM2 `jlist`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct ProcMonit {
    pub memory: u64,
    pub cpu: f32,
}

/// Summary view returned by daemon to CLI (`list`, `jlist`, `describe`, `monit`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcInfo {
    pub pm_id: u32,
    pub pid: u32,
    pub name: String,
    pub namespace: String,
    pub version: String,
    pub exec_mode: ExecMode,
    pub status: ProcStatus,
    pub pm_uptime: u64,
    pub created_at: u64,
    pub restart_time: u32,
    pub unstable_restarts: u32,
    pub exit_code: Option<i32>,
    pub username: String,
    pub watching: bool,
    pub monit: ProcMonit,
    pub pm_exec_path: String,
    pub pm_cwd: String,
    pub exec_interpreter: String,
    pub args: Vec<String>,
    pub interpreter_args: Vec<String>,
    pub pm_out_log_path: String,
    pub pm_err_log_path: String,
    pub pm_pid_path: String,
    pub merge_logs: bool,
    pub autorestart: bool,
    pub autostart: bool,
    pub max_memory_restart: Option<u64>,
    pub cron_restart: Option<String>,
    pub instance_id: u32,
    pub instances_total: u32,
    pub unique_id: String,
    pub tree_pids: Vec<u32>,
    pub git_branch: Option<String>,
    pub git_commit: Option<String>,
    pub env: BTreeMap<String, String>,
}

impl ProcInfo {
    /// Produces an exact PM2 `jlist`-compatible JSON value (`{ pid, name, pm_id, monit, pm2_env }`).
    pub fn to_pm2_jlist_value(&self) -> Value {
        let mut pm2_env = Map::new();
        for (k, v) in &self.env {
            pm2_env.insert(k.clone(), Value::String(v.clone()));
        }
        pm2_env.insert("name".into(), Value::String(self.name.clone()));
        pm2_env.insert("namespace".into(), Value::String(self.namespace.clone()));
        pm2_env.insert("pm_id".into(), Value::Number(self.pm_id.into()));
        pm2_env.insert("status".into(), Value::String(self.status.as_str().into()));
        pm2_env.insert("pm_uptime".into(), Value::Number(self.pm_uptime.into()));
        pm2_env.insert("created_at".into(), Value::Number(self.created_at.into()));
        pm2_env.insert(
            "restart_time".into(),
            Value::Number(self.restart_time.into()),
        );
        pm2_env.insert(
            "unstable_restarts".into(),
            Value::Number(self.unstable_restarts.into()),
        );
        if let Some(code) = self.exit_code {
            pm2_env.insert("exit_code".into(), Value::Number(code.into()));
        }
        pm2_env.insert(
            "exec_mode".into(),
            Value::String(self.exec_mode.as_pm2_str().into()),
        );
        pm2_env.insert(
            "exec_interpreter".into(),
            Value::String(self.exec_interpreter.clone()),
        );
        pm2_env.insert(
            "pm_exec_path".into(),
            Value::String(self.pm_exec_path.clone()),
        );
        pm2_env.insert("pm_cwd".into(), Value::String(self.pm_cwd.clone()));
        pm2_env.insert(
            "pm_out_log_path".into(),
            Value::String(self.pm_out_log_path.clone()),
        );
        pm2_env.insert(
            "pm_err_log_path".into(),
            Value::String(self.pm_err_log_path.clone()),
        );
        pm2_env.insert(
            "pm_pid_path".into(),
            Value::String(self.pm_pid_path.clone()),
        );
        pm2_env.insert(
            "args".into(),
            Value::Array(self.args.iter().cloned().map(Value::String).collect()),
        );
        pm2_env.insert(
            "node_args".into(),
            Value::Array(
                self.interpreter_args
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
        pm2_env.insert("merge_logs".into(), Value::Bool(self.merge_logs));
        pm2_env.insert("autorestart".into(), Value::Bool(self.autorestart));
        pm2_env.insert("autostart".into(), Value::Bool(self.autostart));
        pm2_env.insert("watch".into(), Value::Bool(self.watching));
        pm2_env.insert("username".into(), Value::String(self.username.clone()));
        pm2_env.insert("version".into(), Value::String(self.version.clone()));
        pm2_env.insert("unique_id".into(), Value::String(self.unique_id.clone()));
        pm2_env.insert(
            "NODE_APP_INSTANCE".into(),
            Value::Number(self.instance_id.into()),
        );
        let env_obj: Map<String, Value> = self
            .env
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        pm2_env.insert("env".into(), Value::Object(env_obj));

        serde_json::json!({
            "pid": self.pid,
            "name": self.name,
            "pm_id": self.pm_id,
            "monit": {
                "memory": self.monit.memory,
                "cpu": self.monit.cpu,
            },
            "pm2_env": Value::Object(pm2_env),
        })
    }
}

/// IPC RPC Requests sent over Unix Domain Socket (`~/.pm2/pm3.sock`) using newline-delimited JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum RpcRequest {
    Ping,
    Start {
        specs: Vec<AppSpec>,
        force: bool,
        update_env: bool,
        env_profile: Option<String>,
    },
    Stop {
        target: String,
    },
    Restart {
        target: String,
        update_env: bool,
        caller_env: BTreeMap<String, String>,
        env_profile: Option<String>,
    },
    Reload {
        target: String,
        update_env: bool,
        caller_env: BTreeMap<String, String>,
        env_profile: Option<String>,
    },
    Delete {
        target: String,
    },
    Scale {
        name: String,
        target_count: String,
    },
    Reset {
        target: String,
    },
    Signal {
        signal: String,
        target: String,
    },
    List,
    Describe {
        target: String,
    },
    Flush {
        target: Option<String>,
    },
    ReloadLogs,
    Save {
        snapshot: Option<String>,
        force: bool,
    },
    Resurrect {
        path: Option<PathBuf>,
    },
    DaemonStats,
    KillDaemon,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStats {
    pub daemon_pid: u32,
    pub uptime_ms: u64,
    pub rss_bytes: u64,
    pub home_dir: String,
    pub managed_count: usize,
    pub online_count: usize,
    pub logrotate_enabled: bool,
    pub logrotate_max_size: u64,
    pub logrotate_retain: usize,
    pub logrotate_compress: bool,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RpcResponse {
    Ok {
        message: String,
        #[serde(default)]
        procs: Vec<ProcInfo>,
        #[serde(default)]
        stats: Option<DaemonStats>,
    },
    Error {
        message: String,
    },
}

/// Parses human-friendly byte sizes like `"150M"`, `"1.5G"`, `"512K"`, `"1048576"`.
pub fn parse_byte_size(input: &str) -> Option<u64> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let mut split_idx = s.len();
    for (idx, ch) in s.char_indices() {
        if !(ch.is_ascii_digit() || ch == '.') {
            split_idx = idx;
            break;
        }
    }
    let num_part = s[..split_idx].trim();
    let unit_part = s[split_idx..].trim().to_ascii_uppercase();
    let val: f64 = num_part.parse().ok()?;
    let mult: f64 = match unit_part.as_str() {
        "" | "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0 * 1024.0,
        "G" | "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((val * mult) as u64)
}

/// Parses human-friendly durations like `"1500"` (ms), `"500ms"`, `"5s"`, `"2m"`, `"1h"`.
pub fn parse_duration_ms(input: &str) -> Option<u64> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(ms) = s.parse::<u64>() {
        return Some(ms);
    }
    let mut split_idx = s.len();
    for (idx, ch) in s.char_indices() {
        if !(ch.is_ascii_digit() || ch == '.') {
            split_idx = idx;
            break;
        }
    }
    let val: f64 = s[..split_idx].trim().parse().ok()?;
    let mult = match s[split_idx..].trim().to_ascii_lowercase().as_str() {
        "ms" => 1.0,
        "s" | "sec" | "secs" => 1000.0,
        "m" | "min" | "mins" => 60_000.0,
        "h" | "hr" | "hrs" => 3_600_000.0,
        "d" => 86_400_000.0,
        _ => return None,
    };
    Some((val * mult) as u64)
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes == 0 {
        "0b".to_string()
    } else if b >= GB {
        format!("{:.1}gb", b / GB)
    } else if b >= MB {
        format!("{:.1}mb", b / MB)
    } else if b >= KB {
        format!("{:.1}kb", b / KB)
    } else {
        format!("{bytes}b")
    }
}

pub fn format_uptime(uptime_epoch_ms: u64, now_ms: u64) -> String {
    if uptime_epoch_ms == 0 || now_ms <= uptime_epoch_ms {
        return "0s".to_string();
    }
    let secs = (now_ms - uptime_epoch_ms) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        let d = secs / 86400;
        let h = (secs % 86400) / 3600;
        if h == 0 {
            format!("{d}D")
        } else {
            format!("{d}D {h}h")
        }
    }
}
