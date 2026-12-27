use crate::backup::{load_logrotate_settings, load_pm2_dump, save_pm2_dump, LogRotateSettings};
use crate::config::{resolve_interpreter, shell_split};
use crate::cron_watch::{CronSchedule, FileWatcher};
use crate::logrotate::{rotate_logs_if_needed, spawn_formatted_log_pump};
use crate::metrics::{is_pid_alive, MetricsTracker};
use crate::model::{AppSpec, ExecMode, ProcInfo, ProcMonit, ProcStatus};
use crate::paths::{now_epoch_ms, write_atomic, PmPaths};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub struct ManagedProcess {
    pub pm_id: u32,
    pub instance_id: u32,
    pub instances_total: u32,
    pub spec: AppSpec,
    pub resolved_interpreter: String,
    pub resolved_exec_path: String,
    pub resolved_args: Vec<String>,
    pub out_log_path: PathBuf,
    pub err_log_path: PathBuf,
    pub pid_file_path: PathBuf,
    pub status: ProcStatus,
    pub child: Option<Child>,
    pub pid: u32,
    pub created_at: u64,
    pub pm_uptime: u64,
    pub restart_time: u32,
    pub unstable_restarts: u32,
    pub current_backoff_ms: u64,
    pub exit_code: Option<i32>,
    pub unique_id: String,
    pub username: String,
    pub version: String,
    pub git_branch: Option<String>,
    pub git_commit: Option<String>,
    pub cron_schedule: Option<CronSchedule>,
    pub last_cron_minute: Option<i64>,
    pub next_restart_at_ms: Option<u64>,
    pub watch_debounce_at_ms: Option<u64>,
    pub stop_kill_deadline_ms: Option<u64>,
    pub pending_restart_after_stop: bool,
    pub last_monit: ProcMonit,
    pub last_tree_pids: Vec<u32>,
}

pub struct Supervisor {
    pub paths: PmPaths,
    pub procs: BTreeMap<u32, ManagedProcess>,
    pub next_pm_id: u32,
    pub metrics: MetricsTracker,
    pub watcher: FileWatcher,
    pub logrotate_cfg: LogRotateSettings,
    pub last_logrotate_ms: u64,
    pub last_mem_check_ms: u64,
    pub started_at_ms: u64,
}

impl Supervisor {
    pub fn new(paths: PmPaths) -> Self {
        let _ = paths.ensure_dirs();
        let logrotate_cfg = load_logrotate_settings(&paths);
        Self {
            paths,
            procs: BTreeMap::new(),
            next_pm_id: 0,
            metrics: MetricsTracker::new(),
            watcher: FileWatcher::new(),
            logrotate_cfg,
            last_logrotate_ms: now_epoch_ms(),
            last_mem_check_ms: 0,
            started_at_ms: now_epoch_ms(),
        }
    }

    fn alloc_pm_id(&mut self) -> u32 {
        // Reuse lowest free pm_id if all processes were cleared, otherwise increment cleanly
        if self.procs.is_empty() {
            self.next_pm_id = 0;
        }
        while self.procs.contains_key(&self.next_pm_id) {
            self.next_pm_id += 1;
        }
        let id = self.next_pm_id;
        self.next_pm_id += 1;
        id
    }

    pub fn start_specs(
        &mut self,
        specs: Vec<AppSpec>,
        force: bool,
        update_env: bool,
        env_profile: Option<&str>,
    ) -> Result<Vec<u32>, String> {
        let cpu_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let mut affected_ids = Vec::new();

        for mut spec in specs {
            spec.apply_env_profile(env_profile);

            // Check if process with same name & namespace already exists
            let existing_ids: Vec<u32> = self
                .procs
                .values()
                .filter(|p| p.spec.name == spec.name && p.spec.namespace == spec.namespace)
                .map(|p| p.pm_id)
                .collect();

            if !existing_ids.is_empty() && !force {
                for id in existing_ids {
                    if update_env {
                        if let Some(p) = self.procs.get_mut(&id) {
                            for (k, v) in &spec.env {
                                p.spec.env.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    self.restart_one(id)?;
                    affected_ids.push(id);
                }
                continue;
            }

            let count = spec.resolved_instances(cpu_count).max(1) as u32;
            for inst_idx in 0..count {
                let pm_id = self.alloc_pm_id();
                let mut inst_spec = spec.clone();

                // Apply instance_var (`NODE_APP_INSTANCE`) & optional `increment_var` (e.g. `PORT`)
                inst_spec
                    .env
                    .insert(inst_spec.instance_var.clone(), inst_idx.to_string());
                if let Some(ref inc_key) = inst_spec.increment_var {
                    if let Some(base_val) = inst_spec
                        .env
                        .get(inc_key)
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        inst_spec
                            .env
                            .insert(inc_key.clone(), (base_val + inst_idx as u64).to_string());
                    }
                }

                let should_autostart = inst_spec.autostart
                    && inst_spec
                        .restored_status
                        .as_deref()
                        .map(|s| !s.eq_ignore_ascii_case("stopped"))
                        .unwrap_or(true);

                let mp = self.build_managed_process(pm_id, inst_idx, count, inst_spec);
                self.procs.insert(pm_id, mp);
                if should_autostart {
                    self.spawn_process(pm_id)?;
                }
                affected_ids.push(pm_id);
            }
        }
        Ok(affected_ids)
    }

    fn build_managed_process(
        &mut self,
        pm_id: u32,
        instance_id: u32,
        instances_total: u32,
        spec: AppSpec,
    ) -> ManagedProcess {
        let (interp, uses_interp) = resolve_interpreter(&spec.script, &spec.interpreter, &spec.cwd);
        let (resolved_interpreter, resolved_exec_path, resolved_args) =
            if interp == "sh_inline" {
                let sh = if Path::new("/usr/bin/bash").is_file() {
                    "/usr/bin/bash".to_string()
                } else {
                    "/bin/sh".to_string()
                };
                let full_cmd = if spec.args.is_empty() {
                    spec.script.clone()
                } else {
                    format!("{} {}", spec.script, spec.args.join(" "))
                };
                ("none".to_string(), sh, vec!["-c".to_string(), full_cmd])
            } else if uses_interp {
                let script_path = resolve_script_path(&spec.script, &spec.cwd);
                (interp, script_path, spec.args.clone())
            } else {
                // Direct executable or shell with `-c` (like PM2 dump.pm2 `pm_exec_path: "/usr/bin/bash"`, `args: ["-c", "..."]`)
                let exec_path = if spec.script.contains(' ') && spec.args.is_empty() {
                    let tokens = shell_split(&spec.script);
                    tokens.first().cloned().unwrap_or_else(|| spec.script.clone())
                } else {
                    resolve_script_path(&spec.script, &spec.cwd)
                };
                let args = if spec.script.contains(' ') && spec.args.is_empty() {
                    let tokens = shell_split(&spec.script);
                    tokens.into_iter().skip(1).collect()
                } else {
                    spec.args.clone()
                };
                ("none".to_string(), exec_path, args)
            };

        let out_log_path = spec
            .out_log_path
            .clone()
            .or_else(|| spec.combined_log_path.clone())
            .unwrap_or_else(|| {
                self.paths
                    .default_out_log(&spec.name, pm_id, spec.merge_logs)
            });
        let err_log_path = spec
            .err_log_path
            .clone()
            .or_else(|| spec.combined_log_path.clone())
            .unwrap_or_else(|| {
                self.paths
                    .default_err_log(&spec.name, pm_id, spec.merge_logs)
            });
        let pid_file_path = spec
            .pid_path
            .clone()
            .unwrap_or_else(|| self.paths.default_pid_file(&spec.name, pm_id));

        let (git_branch, git_commit, pkg_ver) = inspect_repo_metadata(&spec.cwd);
        let version = spec
            .version
            .clone()
            .filter(|v| !v.is_empty() && v != "N/A")
            .or(pkg_ver)
            .or_else(|| git_commit.clone())
            .unwrap_or_else(|| "N/A".to_string());

        let username = spec
            .username
            .clone()
            .or_else(|| env::var("USER").ok())
            .or_else(|| env::var("LOGNAME").ok())
            .unwrap_or_else(|| "root".to_string());

        let cron_schedule = spec
            .cron_restart
            .as_deref()
            .and_then(|expr| CronSchedule::parse(expr).ok());

        let now = now_epoch_ms();
        let unique_id = spec
            .restored_unique_id
            .clone()
            .unwrap_or_else(|| generate_uuid_v4_like(pm_id, now));

        if !spec.watch.is_empty() {
            self.watcher
                .register(pm_id, &spec.watch, &spec.ignore_watch);
        }

        ManagedProcess {
            pm_id,
            instance_id,
            instances_total,
            created_at: spec.restored_created_at.unwrap_or(now),
            restart_time: spec.restored_restart_time.unwrap_or(0),
            spec,
            resolved_interpreter,
            resolved_exec_path,
            resolved_args,
            out_log_path,
            err_log_path,
            pid_file_path,
            status: ProcStatus::Stopped,
            child: None,
            pid: 0,
            pm_uptime: 0,
            unstable_restarts: 0,
            current_backoff_ms: 0,
            exit_code: None,
            unique_id,
            username,
            version,
            git_branch,
            git_commit,
            cron_schedule,
            last_cron_minute: None,
            next_restart_at_ms: None,
            watch_debounce_at_ms: None,
            stop_kill_deadline_ms: None,
            pending_restart_after_stop: false,
            last_monit: ProcMonit::default(),
            last_tree_pids: Vec::new(),
        }
    }

    pub fn spawn_process(&mut self, pm_id: u32) -> Result<u32, String> {
        let Some(mp) = self.procs.get_mut(&pm_id) else {
            return Err(format!("Process {pm_id} not found"));
        };

        // Ensure cwd and log directories exist
        if !mp.spec.cwd.exists() {
            return Err(format!(
                "Working directory does not exist: {}",
                mp.spec.cwd.display()
            ));
        }
        if let Some(p) = mp.out_log_path.parent() {
            let _ = fs::create_dir_all(p);
        }
        if let Some(p) = mp.err_log_path.parent() {
            let _ = fs::create_dir_all(p);
        }
        if let Some(p) = mp.pid_file_path.parent() {
            let _ = fs::create_dir_all(p);
        }

        let (program, full_args) = if mp.resolved_interpreter != "none" {
            let mut a = mp.spec.interpreter_args.clone();
            a.push(mp.resolved_exec_path.clone());
            a.extend(mp.resolved_args.iter().cloned());
            (mp.resolved_interpreter.clone(), a)
        } else {
            (mp.resolved_exec_path.clone(), mp.resolved_args.clone())
        };

        let mut cmd = Command::new(&program);
        cmd.args(&full_args)
            .current_dir(&mp.spec.cwd)
            .stdin(Stdio::null());

        // Apply `filter_env` against daemon's environment
        if !mp.spec.filter_env.is_empty() {
            for (k, _) in env::vars() {
                if mp
                    .spec
                    .filter_env
                    .iter()
                    .any(|prefix| k.starts_with(prefix))
                {
                    cmd.env_remove(&k);
                }
            }
        }
        cmd.env("PM2_HOME", &self.paths.home);
        cmd.env("pm_id", pm_id.to_string());
        for (k, v) in &mp.spec.env {
            cmd.env(k, v);
        }

        let needs_pump = mp.spec.log_date_format.is_some()
            || mp.spec.log_type_json
            || (mp.spec.combined_log_path.is_some()
                && mp.spec.combined_log_path.as_ref() != Some(&mp.out_log_path));

        if mp.spec.disable_logs {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        } else if needs_pump {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        } else {
            // Zero-CPU direct kernel O_APPEND redirection!
            let out_f = open_append_file(&mp.out_log_path)
                .map_err(|e| format!("Cannot open {}: {e}", mp.out_log_path.display()))?;
            let err_f = open_append_file(&mp.err_log_path)
                .map_err(|e| format!("Cannot open {}: {e}", mp.err_log_path.display()))?;
            cmd.stdout(Stdio::from(out_f)).stderr(Stdio::from(err_f));
        }

        let uid_opt = mp.spec.uid;
        let gid_opt = mp.spec.gid;
        unsafe {
            cmd.pre_exec(move || {
                // Dedicated process group for reliable `treekill` without signaling pm3 daemon
                libc::setpgid(0, 0);
                if let Some(gid) = gid_opt {
                    if libc::setgid(gid) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if let Some(uid) = uid_opt {
                    if libc::setuid(uid) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn '{}': {e}", program))?;
        let pid = child.id();

        if !mp.spec.disable_logs && needs_pump {
            if let Some(stdout) = child.stdout.take() {
                spawn_formatted_log_pump(
                    stdout,
                    mp.out_log_path.clone(),
                    mp.spec.combined_log_path.clone(),
                    mp.spec.name.clone(),
                    pm_id,
                    "out",
                    mp.spec.log_type_json,
                );
            }
            if let Some(stderr) = child.stderr.take() {
                spawn_formatted_log_pump(
                    stderr,
                    mp.err_log_path.clone(),
                    mp.spec.combined_log_path.clone(),
                    mp.spec.name.clone(),
                    pm_id,
                    "err",
                    mp.spec.log_type_json,
                );
            }
        }

        let _ = write_atomic(&mp.pid_file_path, format!("{pid}\n").as_bytes());

        mp.pid = pid;
        mp.child = Some(child);
        mp.status = ProcStatus::Online;
        mp.pm_uptime = now_epoch_ms();
        mp.next_restart_at_ms = None;
        mp.stop_kill_deadline_ms = None;
        mp.pending_restart_after_stop = false;

        if let Some(ref hook) = mp.spec.post_start_hook {
            let cwd = mp.spec.cwd.clone();
            let hook_cmd = hook.clone();
            let _ = Command::new("/bin/sh")
                .args(["-c", &hook_cmd])
                .current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }

        Ok(pid)
    }

    /// Resolves a PM2 target selector (`"all"`, numeric `pm_id`, `name`, or `namespace`) to matching `pm_id`s.
    pub fn resolve_targets(&self, target: &str) -> Vec<u32> {
        let t = target.trim();
        if t.eq_ignore_ascii_case("all") {
            return self.procs.keys().copied().collect();
        }
        if let Ok(id) = t.parse::<u32>() {
            if self.procs.contains_key(&id) {
                return vec![id];
            }
        }
        let by_name: Vec<u32> = self
            .procs
            .values()
            .filter(|p| p.spec.name == t)
            .map(|p| p.pm_id)
            .collect();
        if !by_name.is_empty() {
            return by_name;
        }
        self.procs
            .values()
            .filter(|p| p.spec.namespace == t)
            .map(|p| p.pm_id)
            .collect()
    }

    pub fn initiate_stop(&mut self, pm_id: u32, restart_after: bool) {
        let Some(mp) = self.procs.get_mut(&pm_id) else {
            return;
        };
        mp.next_restart_at_ms = None;
        mp.watch_debounce_at_ms = None;
        mp.pending_restart_after_stop = restart_after;

        if mp.pid == 0 || !is_pid_alive(mp.pid) {
            self.finalize_stopped(pm_id, Some(0));
            return;
        }

        if let Some(ref pre) = mp.spec.pre_stop_hook {
            let _ = Command::new("/bin/sh")
                .args(["-c", pre])
                .current_dir(&mp.spec.cwd)
                .status();
        }

        mp.status = ProcStatus::Stopping;
        let sig = parse_signal_name(&mp.spec.kill_signal).unwrap_or(libc::SIGINT);
        send_signal_to_proc(mp.pid, sig, mp.spec.treekill);
        mp.stop_kill_deadline_ms = Some(now_epoch_ms() + mp.spec.kill_timeout_ms);
    }

    pub fn stop_blocking_short(&mut self, pm_id: u32) {
        self.initiate_stop(pm_id, false);
        let deadline = now_epoch_ms()
            + self
                .procs
                .get(&pm_id)
                .map(|p| p.spec.kill_timeout_ms)
                .unwrap_or(1600);
        while now_epoch_ms() < deadline {
            self.reap_children();
            if self
                .procs
                .get(&pm_id)
                .map(|p| p.status == ProcStatus::Stopped)
                .unwrap_or(true)
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if let Some(mp) = self.procs.get(&pm_id) {
            if mp.pid != 0 {
                send_signal_to_proc(mp.pid, libc::SIGKILL, mp.spec.treekill);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        self.reap_children();
        self.finalize_stopped(pm_id, None);
    }

    pub fn restart_one(&mut self, pm_id: u32) -> Result<(), String> {
        let was_running = self
            .procs
            .get(&pm_id)
            .map(|p| p.pid != 0 && is_pid_alive(p.pid))
            .ok_or_else(|| format!("Process {pm_id} not found"))?;
        if was_running {
            self.stop_blocking_short(pm_id);
        }
        if let Some(mp) = self.procs.get_mut(&pm_id) {
            mp.restart_time = mp.restart_time.saturating_add(1);
            mp.unstable_restarts = 0;
            mp.current_backoff_ms = 0;
        }
        self.spawn_process(pm_id)?;
        Ok(())
    }

    /// Rolling sequential reload across instances so remaining instances stay online while each instance restarts.
    pub fn reload_targets(
        &mut self,
        ids: &[u32],
        update_env: bool,
        caller_env: &BTreeMap<String, String>,
        env_profile: Option<&str>,
    ) -> Result<(), String> {
        for &id in ids {
            if let Some(mp) = self.procs.get_mut(&id) {
                if update_env {
                    for (k, v) in caller_env {
                        if mp.spec.env.contains_key(k) || k.starts_with("NODE_") || k == "PORT" {
                            mp.spec.env.insert(k.clone(), v.clone());
                        }
                    }
                }
                mp.spec.apply_env_profile(env_profile);
            }
            self.restart_one(id)?;
            if ids.len() > 1 {
                // Brief readiness grace period between instances in rolling reload
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
        }
        Ok(())
    }

    pub fn delete_one(&mut self, pm_id: u32) -> bool {
        if !self.procs.contains_key(&pm_id) {
            return false;
        }
        self.stop_blocking_short(pm_id);
        self.watcher.unregister(pm_id);
        self.metrics.remove(pm_id);
        if let Some(removed) = self.procs.remove(&pm_id) {
            let _ = fs::remove_file(&removed.pid_file_path);
        }
        true
    }

    pub fn scale_app(&mut self, name: &str, count_expr: &str) -> Result<usize, String> {
        let existing: Vec<u32> = self
            .procs
            .values()
            .filter(|p| p.spec.name == name)
            .map(|p| p.pm_id)
            .collect();
        if existing.is_empty() {
            return Err(format!("Application '{name}' not found"));
        }
        let cur_len = existing.len() as i32;
        let cpu_count = std::thread::available_parallelism()
            .map(|n| n.get() as i32)
            .unwrap_or(1);

        let target_count: usize = if count_expr.eq_ignore_ascii_case("max") {
            cpu_count as usize
        } else if let Some(add) = count_expr.strip_prefix('+') {
            let delta: i32 = add.parse().map_err(|_| "Invalid +N scale")?;
            (cur_len + delta).max(1) as usize
        } else if let Some(sub) = count_expr.strip_prefix('-') {
            let delta: i32 = sub.parse().map_err(|_| "Invalid -N scale")?;
            (cur_len - delta).max(1) as usize
        } else {
            count_expr
                .parse::<usize>()
                .map_err(|_| format!("Invalid scale count '{count_expr}'"))?
                .max(1)
        };

        if target_count > existing.len() {
            let mut template = self.procs[&existing[0]].spec.clone();
            template.instances = 1;
            template.exec_mode = ExecMode::Cluster;
            let to_add = target_count - existing.len();
            for offset in 0..to_add {
                let inst_idx = (existing.len() + offset) as u32;
                let pm_id = self.alloc_pm_id();
                let mut sp = template.clone();
                sp.env
                    .insert(sp.instance_var.clone(), inst_idx.to_string());
                if let Some(ref inc_key) = sp.increment_var {
                    if let Some(base_val) = sp.env.get(inc_key).and_then(|v| v.parse::<u64>().ok())
                    {
                        sp.env
                            .insert(inc_key.clone(), (base_val + inst_idx as u64).to_string());
                    }
                }
                let mp = self.build_managed_process(pm_id, inst_idx, target_count as u32, sp);
                self.procs.insert(pm_id, mp);
                self.spawn_process(pm_id)?;
            }
        } else if target_count < existing.len() {
            for &id in existing.iter().skip(target_count) {
                self.delete_one(id);
            }
        }

        // Update instances_total across remaining instances
        let final_ids: Vec<u32> = self
            .procs
            .values()
            .filter(|p| p.spec.name == name)
            .map(|p| p.pm_id)
            .collect();
        let total = final_ids.len() as u32;
        for (idx, id) in final_ids.iter().enumerate() {
            if let Some(mp) = self.procs.get_mut(id) {
                mp.instance_id = idx as u32;
                mp.instances_total = total;
                if total > 1 {
                    mp.spec.exec_mode = ExecMode::Cluster;
                }
            }
        }
        Ok(final_ids.len())
    }

    fn finalize_stopped(&mut self, pm_id: u32, code: Option<i32>) {
        if let Some(mp) = self.procs.get_mut(&pm_id) {
            mp.pid = 0;
            mp.child = None;
            mp.pm_uptime = 0;
            mp.stop_kill_deadline_ms = None;
            mp.last_monit = ProcMonit::default();
            mp.last_tree_pids.clear();
            if let Some(c) = code {
                mp.exit_code = Some(c);
            }
            mp.status = ProcStatus::Stopped;
            let _ = fs::remove_file(&mp.pid_file_path);
        }
        self.metrics.remove(pm_id);
    }

    /// Reaps any exited child processes immediately upon `SIGCHLD` wakeup (0ms polling delay!).
    pub fn reap_children(&mut self) {
        let now = now_epoch_ms();
        let ids: Vec<u32> = self.procs.keys().copied().collect();
        for pm_id in ids {
            let mut exited: Option<i32> = None;
            if let Some(mp) = self.procs.get_mut(&pm_id) {
                if let Some(ref mut child) = mp.child {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            let code = status.code().unwrap_or(128);
                            exited = Some(code);
                        }
                        Ok(None) => {}
                        Err(_) => exited = Some(-1),
                    }
                }
            }

            if let Some(code) = exited {
                let (was_stopping, restart_after_stop) = self
                    .procs
                    .get(&pm_id)
                    .map(|p| {
                        (
                            p.status == ProcStatus::Stopping,
                            p.pending_restart_after_stop,
                        )
                    })
                    .unwrap_or((false, false));

                if was_stopping {
                    self.finalize_stopped(pm_id, Some(code));
                    if restart_after_stop {
                        let _ = self.spawn_process(pm_id);
                    }
                    continue;
                }

                // Unexpected child exit -> evaluate PM2 `autorestart`, `min_uptime`, `max_restarts`, `restart_delay`, `exp_backoff_restart_delay`
                if let Some(mp) = self.procs.get_mut(&pm_id) {
                    let ran_for_ms = now.saturating_sub(mp.pm_uptime);
                    mp.pid = 0;
                    mp.child = None;
                    mp.pm_uptime = 0;
                    mp.exit_code = Some(code);
                    mp.last_monit = ProcMonit::default();
                    mp.last_tree_pids.clear();
                    let _ = fs::remove_file(&mp.pid_file_path);

                    if !mp.spec.autorestart {
                        mp.status = if code == 0 {
                            ProcStatus::Stopped
                        } else {
                            ProcStatus::Errored
                        };
                        continue;
                    }

                    if ran_for_ms < mp.spec.min_uptime_ms {
                        mp.unstable_restarts = mp.unstable_restarts.saturating_add(1);
                    } else {
                        mp.unstable_restarts = 0;
                        mp.current_backoff_ms = 0;
                    }

                    if mp.spec.max_restarts > 0 && mp.unstable_restarts >= mp.spec.max_restarts {
                        mp.status = ProcStatus::Errored;
                        mp.next_restart_at_ms = None;
                        continue;
                    }

                    let delay = if mp.spec.exp_backoff_restart_delay_ms > 0 {
                        let next_b = if mp.current_backoff_ms == 0 {
                            mp.spec.exp_backoff_restart_delay_ms
                        } else {
                            (mp.current_backoff_ms * 2).min(15_000)
                        };
                        mp.current_backoff_ms = next_b;
                        next_b
                    } else {
                        mp.spec.restart_delay_ms
                    };

                    mp.restart_time = mp.restart_time.saturating_add(1);
                    if delay == 0 {
                        let _ = self.spawn_process(pm_id);
                    } else {
                        mp.status = ProcStatus::WaitingRestart;
                        mp.next_restart_at_ms = Some(now + delay);
                    }
                }
            }
        }
    }

    /// Periodic maintenance driven ONLY when adaptive poll timer wakes up (never busy-loops).
    pub fn tick_timers_and_policies(&mut self) {
        let now = now_epoch_ms();

        // 1. Check `inotify` file-watch events
        let changed_watch_ids: HashSet<u32> = self.watcher.drain_changed_pm_ids();
        for id in changed_watch_ids {
            if let Some(mp) = self.procs.get_mut(&id) {
                if mp.status == ProcStatus::Online {
                    mp.watch_debounce_at_ms = Some(now + mp.spec.watch_delay_ms);
                }
            }
        }

        let ids: Vec<u32> = self.procs.keys().copied().collect();
        let mut to_spawn = Vec::new();
        let mut to_restart = Vec::new();

        for id in ids {
            let Some(mp) = self.procs.get_mut(&id) else {
                continue;
            };

            // 2. Enforce `kill_timeout` escalation (`SIGKILL`) on stuck stopping processes
            if let Some(deadline) = mp.stop_kill_deadline_ms {
                if now >= deadline && mp.pid != 0 {
                    send_signal_to_proc(mp.pid, libc::SIGKILL, mp.spec.treekill);
                    mp.stop_kill_deadline_ms = None;
                }
            }

            // 3. Delayed autorestart wakeup
            if let Some(at) = mp.next_restart_at_ms {
                if now >= at && mp.status == ProcStatus::WaitingRestart {
                    mp.next_restart_at_ms = None;
                    to_spawn.push(id);
                }
            }

            // 4. Debounced file-watch restart
            if let Some(at) = mp.watch_debounce_at_ms {
                if now >= at {
                    mp.watch_debounce_at_ms = None;
                    if mp.status == ProcStatus::Online {
                        to_restart.push(id);
                    }
                }
            }

            // 5. `cron_restart` schedule check
            if mp.status == ProcStatus::Online {
                if let Some(ref sched) = mp.cron_schedule {
                    if let Some(cur_min) = sched.matches_local_now() {
                        if mp.last_cron_minute != Some(cur_min) {
                            mp.last_cron_minute = Some(cur_min);
                            to_restart.push(id);
                        }
                    }
                }
            }
        }

        // 6. `max_memory_restart` check (only sampled when at least one app configures `max_memory_restart`, every 5s)
        let any_mem_limit = self
            .procs
            .values()
            .any(|p| p.status == ProcStatus::Online && p.spec.max_memory_restart.is_some());
        if any_mem_limit && now.saturating_sub(self.last_mem_check_ms) >= 5_000 {
            self.last_mem_check_ms = now;
            let check_ids: Vec<(u32, u32, u64)> = self
                .procs
                .values()
                .filter_map(|p| {
                    if p.status == ProcStatus::Online {
                        p.spec.max_memory_restart.map(|lim| (p.pm_id, p.pid, lim))
                    } else {
                        None
                    }
                })
                .collect();
            for (id, pid, limit) in check_ids {
                let (monit, tree) = self.metrics.sample_process(id, pid);
                if let Some(mp) = self.procs.get_mut(&id) {
                    mp.last_monit = monit;
                    mp.last_tree_pids = tree;
                }
                if monit.memory > limit && !to_restart.contains(&id) {
                    to_restart.push(id);
                }
            }
        }

        for id in to_spawn {
            let _ = self.spawn_process(id);
        }
        for id in to_restart {
            let _ = self.restart_one(id);
        }

        // 7. Native zero-overhead logrotate check
        let lr_interval_ms = self.logrotate_cfg.worker_interval_secs.saturating_mul(1000);
        if self.logrotate_cfg.enabled
            && lr_interval_ms > 0
            && now.saturating_sub(self.last_logrotate_ms) >= lr_interval_ms
        {
            self.last_logrotate_ms = now;
            self.run_logrotate_now();
        }
    }

    /// Computes optimal `poll()` sleep timeout in milliseconds.
    /// When no timers, memory limits, or cron jobs are pending, sleeps for minutes (`-1` or `60_000ms` for logrotate) -> 0.00% idle CPU!
    pub fn next_poll_timeout_ms(&self) -> i32 {
        let now = now_epoch_ms();
        let mut min_wait: Option<u64> = None;
        let mut consider = |target_ms: u64| {
            let w = target_ms.saturating_sub(now);
            min_wait = Some(min_wait.map_or(w, |cur| cur.min(w)));
        };

        for mp in self.procs.values() {
            if let Some(t) = mp.stop_kill_deadline_ms {
                consider(t);
            }
            if let Some(t) = mp.next_restart_at_ms {
                consider(t);
            }
            if let Some(t) = mp.watch_debounce_at_ms {
                consider(t);
            }
            if mp.status == ProcStatus::Online && mp.spec.max_memory_restart.is_some() {
                consider(self.last_mem_check_ms + 5_000);
            }
            if mp.status == ProcStatus::Online && mp.cron_schedule.is_some() {
                // Wake right after the next minute boundary
                let secs_in_min = (now / 1000) % 60;
                let ms_to_next_min = (60 - secs_in_min) * 1000 + 50;
                consider(now + ms_to_next_min);
            }
        }

        #[cfg(not(target_os = "linux"))]
        if self.watcher.has_watches() {
            consider(now + 1500);
        }

        if self.logrotate_cfg.enabled && !self.procs.is_empty() {
            consider(
                self.last_logrotate_ms
                    + self.logrotate_cfg.worker_interval_secs.max(15) * 1000,
            );
        }

        match min_wait {
            Some(ms) => ms.clamp(10, 300_000) as i32,
            None => -1, // Infinite block until socket RPC or SIGCHLD! Literal 0.00% CPU!
        }
    }

    pub fn run_logrotate_now(&mut self) {
        self.logrotate_cfg = load_logrotate_settings(&self.paths);
        let mut files = Vec::with_capacity(self.procs.len() * 2 + 1);
        files.push(self.paths.daemon_log_file.clone());
        for mp in self.procs.values() {
            files.push(mp.out_log_path.clone());
            if mp.err_log_path != mp.out_log_path {
                files.push(mp.err_log_path.clone());
            }
            if let Some(ref c) = mp.spec.combined_log_path {
                files.push(c.clone());
            }
        }
        rotate_logs_if_needed(&files, &self.logrotate_cfg);
    }

    pub fn collect_proc_infos(&mut self, filter_ids: Option<&[u32]>) -> Vec<ProcInfo> {
        let ids: Vec<u32> = match filter_ids {
            Some(list) => list.to_vec(),
            None => self.procs.keys().copied().collect(),
        };
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let pid = match self.procs.get(&id) {
                Some(p) => p.pid,
                None => continue,
            };
            let (monit, tree) = if pid != 0 {
                self.metrics.sample_process(id, pid)
            } else {
                (ProcMonit::default(), Vec::new())
            };
            if let Some(mp) = self.procs.get_mut(&id) {
                mp.last_monit = monit;
                mp.last_tree_pids = tree.clone();
                out.push(ProcInfo {
                    pm_id: mp.pm_id,
                    pid: mp.pid,
                    name: mp.spec.name.clone(),
                    namespace: mp.spec.namespace.clone(),
                    version: mp.version.clone(),
                    exec_mode: mp.spec.exec_mode,
                    status: mp.status,
                    pm_uptime: mp.pm_uptime,
                    created_at: mp.created_at,
                    restart_time: mp.restart_time,
                    unstable_restarts: mp.unstable_restarts,
                    exit_code: mp.exit_code,
                    username: mp.username.clone(),
                    watching: !mp.spec.watch.is_empty(),
                    monit,
                    pm_exec_path: mp.resolved_exec_path.clone(),
                    pm_cwd: mp.spec.cwd.to_string_lossy().into_owned(),
                    exec_interpreter: mp.resolved_interpreter.clone(),
                    args: mp.resolved_args.clone(),
                    interpreter_args: mp.spec.interpreter_args.clone(),
                    pm_out_log_path: mp.out_log_path.to_string_lossy().into_owned(),
                    pm_err_log_path: mp.err_log_path.to_string_lossy().into_owned(),
                    pm_pid_path: mp.pid_file_path.to_string_lossy().into_owned(),
                    merge_logs: mp.spec.merge_logs,
                    autorestart: mp.spec.autorestart,
                    autostart: mp.spec.autostart,
                    max_memory_restart: mp.spec.max_memory_restart,
                    cron_restart: mp.spec.cron_restart.clone(),
                    instance_id: mp.instance_id,
                    instances_total: mp.instances_total,
                    unique_id: mp.unique_id.clone(),
                    tree_pids: tree,
                    git_branch: mp.git_branch.clone(),
                    git_commit: mp.git_commit.clone(),
                    env: mp.spec.env.clone(),
                });
            }
        }
        out
    }

    /// Exports canonical PM2 `dump.pm2` entries (100% compatible with both `pm2 resurrect` and `pm3 resurrect`).
    pub fn build_pm2_dump_entries(&self) -> Vec<Value> {
        let mut entries = Vec::with_capacity(self.procs.len());
        for mp in self.procs.values() {
            let mut obj = mp.spec.extra_pm2_fields.clone();
            // Flattened top-level env keys (matching PM2's dump.pm2 format)
            for (k, v) in &mp.spec.env {
                obj.insert(k.clone(), Value::String(v.clone()));
            }
            let env_map: Map<String, Value> = mp
                .spec
                .env
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect();
            obj.insert("env".into(), Value::Object(env_map));
            obj.insert("name".into(), Value::String(mp.spec.name.clone()));
            obj.insert("namespace".into(), Value::String(mp.spec.namespace.clone()));
            obj.insert(
                "pm_exec_path".into(),
                Value::String(mp.resolved_exec_path.clone()),
            );
            obj.insert(
                "pm_cwd".into(),
                Value::String(mp.spec.cwd.to_string_lossy().into_owned()),
            );
            obj.insert(
                "exec_interpreter".into(),
                Value::String(mp.resolved_interpreter.clone()),
            );
            obj.insert(
                "exec_mode".into(),
                Value::String(mp.spec.exec_mode.as_pm2_str().into()),
            );
            obj.insert(
                "args".into(),
                Value::Array(
                    mp.resolved_args
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
            obj.insert(
                "node_args".into(),
                Value::Array(
                    mp.spec
                        .interpreter_args
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
            obj.insert(
                "pm_out_log_path".into(),
                Value::String(mp.out_log_path.to_string_lossy().into_owned()),
            );
            obj.insert(
                "pm_err_log_path".into(),
                Value::String(mp.err_log_path.to_string_lossy().into_owned()),
            );
            obj.insert(
                "pm_pid_path".into(),
                Value::String(mp.pid_file_path.to_string_lossy().into_owned()),
            );
            obj.insert("merge_logs".into(), Value::Bool(mp.spec.merge_logs));
            obj.insert("autorestart".into(), Value::Bool(mp.spec.autorestart));
            obj.insert("autostart".into(), Value::Bool(mp.spec.autostart));
            obj.insert("watch".into(), Value::Bool(!mp.spec.watch.is_empty()));
            obj.insert("treekill".into(), Value::Bool(mp.spec.treekill));
            obj.insert(
                "instance_var".into(),
                Value::String(mp.spec.instance_var.clone()),
            );
            obj.insert(
                "filter_env".into(),
                Value::Array(
                    mp.spec
                        .filter_env
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
            obj.insert(
                "restart_delay".into(),
                Value::Number(mp.spec.restart_delay_ms.into()),
            );
            obj.insert(
                "restart_time".into(),
                Value::Number(mp.restart_time.into()),
            );
            obj.insert(
                "unstable_restarts".into(),
                Value::Number(mp.unstable_restarts.into()),
            );
            obj.insert("created_at".into(), Value::Number(mp.created_at.into()));
            obj.insert("pm_uptime".into(), Value::Number(mp.pm_uptime.into()));
            obj.insert("status".into(), Value::String(mp.status.as_str().into()));
            if let Some(code) = mp.exit_code {
                obj.insert("exit_code".into(), Value::Number(code.into()));
            }
            obj.insert("unique_id".into(), Value::String(mp.unique_id.clone()));
            obj.insert("username".into(), Value::String(mp.username.clone()));
            obj.insert("version".into(), Value::String(mp.version.clone()));
            if let Some(mm) = mp.spec.max_memory_restart {
                obj.insert("max_memory_restart".into(), Value::Number(mm.into()));
            }
            if let Some(ref cr) = mp.spec.cron_restart {
                obj.insert("cron_restart".into(), Value::String(cr.clone()));
            }
            obj.insert("pmx".into(), Value::Bool(true));
            obj.insert("automation".into(), Value::Bool(true));
            obj.insert("vizion".into(), Value::Bool(true));
            obj.insert("windowsHide".into(), Value::Bool(true));
            entries.push(Value::Object(obj));
        }
        entries
    }

    pub fn save_dump(&self, snapshot: Option<&str>, force: bool) -> Result<PathBuf, String> {
        let entries = self.build_pm2_dump_entries();
        if entries.is_empty() && !force {
            return Err(
                "Process list is empty; pass --force to overwrite dump.pm2 with an empty list"
                    .to_string(),
            );
        }
        save_pm2_dump(&self.paths, &entries, snapshot)
    }

    pub fn resurrect(&mut self, custom_path: Option<&Path>) -> Result<(usize, PathBuf), String> {
        let (specs, used_path) = load_pm2_dump(&self.paths, custom_path)?;
        let existing_uids: HashSet<String> = self
            .procs
            .values()
            .map(|p| p.unique_id.clone())
            .collect();
        let mut fresh_specs = Vec::new();
        for sp in specs {
            if let Some(ref uid) = sp.restored_unique_id {
                if existing_uids.contains(uid) {
                    continue;
                }
            }
            fresh_specs.push(sp);
        }
        // Each entry in dump.pm2 represents an individual instance (including multi-instance clusters sharing `name`)
        let ids = self.start_specs(fresh_specs, true, false, None)?;

        // Recompute `instance_id` and `instances_total` per (name, namespace) group
        let mut groups: BTreeMap<(String, String), Vec<u32>> = BTreeMap::new();
        for mp in self.procs.values() {
            groups
                .entry((mp.spec.name.clone(), mp.spec.namespace.clone()))
                .or_default()
                .push(mp.pm_id);
        }
        for group_ids in groups.values() {
            let total = group_ids.len() as u32;
            for (idx, pm_id) in group_ids.iter().enumerate() {
                if let Some(mp) = self.procs.get_mut(pm_id) {
                    mp.instance_id = idx as u32;
                    mp.instances_total = total;
                }
            }
        }
        Ok((ids.len(), used_path))
    }

    pub fn flush_logs(&self, target: Option<&str>) -> usize {
        let mut truncated = 0usize;
        if let Some(t) = target.filter(|s| !s.eq_ignore_ascii_case("all")) {
            let ids = self.resolve_targets(t);
            for id in ids {
                if let Some(mp) = self.procs.get(&id) {
                    if truncate_file(&mp.out_log_path) {
                        truncated += 1;
                    }
                    if mp.err_log_path != mp.out_log_path && truncate_file(&mp.err_log_path) {
                        truncated += 1;
                    }
                }
            }
        } else {
            let _ = truncate_file(&self.paths.daemon_log_file);
            if let Ok(rd) = fs::read_dir(&self.paths.logs_dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("log") && truncate_file(&p) {
                        truncated += 1;
                    }
                }
            }
            for mp in self.procs.values() {
                let _ = truncate_file(&mp.out_log_path);
                let _ = truncate_file(&mp.err_log_path);
            }
        }
        truncated
    }

    pub fn shutdown_all(&mut self) {
        let ids: Vec<u32> = self.procs.keys().copied().collect();
        for &id in &ids {
            self.initiate_stop(id, false);
        }
        let deadline = now_epoch_ms() + 1800;
        while now_epoch_ms() < deadline {
            self.reap_children();
            if self.procs.values().all(|p| p.pid == 0) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        for &id in &ids {
            if let Some(mp) = self.procs.get(&id) {
                if mp.pid != 0 {
                    send_signal_to_proc(mp.pid, libc::SIGKILL, mp.spec.treekill);
                }
            }
            self.finalize_stopped(id, None);
        }
    }
}

fn open_append_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

fn truncate_file(path: &Path) -> bool {
    if path == Path::new("/dev/null") || !path.is_file() {
        return false;
    }
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|f| f.set_len(0))
        .is_ok()
}

fn resolve_script_path(script: &str, cwd: &Path) -> String {
    let p = Path::new(script);
    if p.is_absolute() {
        return script.to_string();
    }
    let joined = cwd.join(p);
    if joined.exists() {
        return joined.to_string_lossy().into_owned();
    }
    if let Some(found) = crate::config::which_in_path(script) {
        return found.to_string_lossy().into_owned();
    }
    joined.to_string_lossy().into_owned()
}

pub fn parse_signal_name(sig: &str) -> Option<i32> {
    let s = sig.trim().to_ascii_uppercase();
    if let Ok(num) = s.parse::<i32>() {
        return Some(num);
    }
    let stripped = s.strip_prefix("SIG").unwrap_or(&s);
    match stripped {
        "HUP" => Some(libc::SIGHUP),
        "INT" => Some(libc::SIGINT),
        "QUIT" => Some(libc::SIGQUIT),
        "KILL" => Some(libc::SIGKILL),
        "USR1" => Some(libc::SIGUSR1),
        "USR2" => Some(libc::SIGUSR2),
        "TERM" => Some(libc::SIGTERM),
        "CONT" => Some(libc::SIGCONT),
        "STOP" => Some(libc::SIGSTOP),
        "ALRM" => Some(libc::SIGALRM),
        _ => None,
    }
}

pub fn send_signal_to_proc(pid: u32, sig: i32, treekill: bool) {
    if pid == 0 {
        return;
    }
    #[cfg(target_os = "linux")]
    if treekill {
        let mut tree = Vec::new();
        crate::metrics::collect_tree_pids_linux(pid, &mut tree);
        // Signal children leaves first, then root + process group
        for &cpid in tree.iter().rev() {
            unsafe {
                libc::kill(cpid as libc::pid_t, sig);
            }
        }
    }
    unsafe {
        if treekill {
            // Signal entire process group created via `setpgid(0, 0)`
            if libc::kill(-(pid as libc::pid_t), sig) != 0 {
                libc::kill(pid as libc::pid_t, sig);
            }
        } else {
            libc::kill(pid as libc::pid_t, sig);
        }
    }
}

/// Zero-process-spawn git branch/commit + `package.json` / `Cargo.toml` version reader (`vizion` equivalent with 0 overhead!).
fn inspect_repo_metadata(cwd: &Path) -> (Option<String>, Option<String>, Option<String>) {
    let mut pkg_version = None;
    let pkg_json = cwd.join("package.json");
    if pkg_json.is_file() {
        if let Ok(raw) = fs::read_to_string(&pkg_json) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                pkg_version = v.get("version").and_then(Value::as_str).map(String::from);
            }
        }
    }

    let mut cur = Some(cwd);
    while let Some(dir) = cur {
        let git_dir = dir.join(".git");
        if git_dir.is_dir() {
            let head_file = git_dir.join("HEAD");
            if let Ok(head_raw) = fs::read_to_string(head_file) {
                let h = head_raw.trim();
                if let Some(ref_rel) = h.strip_prefix("ref: ") {
                    let branch = ref_rel
                        .strip_prefix("refs/heads/")
                        .unwrap_or(ref_rel)
                        .to_string();
                    let ref_path = git_dir.join(ref_rel);
                    let commit = fs::read_to_string(ref_path)
                        .ok()
                        .map(|c| c.trim().chars().take(7).collect::<String>());
                    return (Some(branch), commit, pkg_version);
                } else if h.len() >= 7 {
                    return (None, Some(h.chars().take(7).collect()), pkg_version);
                }
            }
            break;
        }
        cur = dir.parent();
    }
    (None, None, pkg_version)
}

fn generate_uuid_v4_like(pm_id: u32, now_ms: u64) -> String {
    let pid = unsafe { libc::getpid() as u64 };
    let a = now_ms.wrapping_mul(6364136223846793005).wrapping_add(pid);
    let b = a
        .rotate_left(29)
        .wrapping_mul(1442695040888963407)
        .wrapping_add(pm_id as u64);
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        (a >> 32) as u32,
        (a & 0xffff) as u16,
        ((a >> 16) & 0x0fff) as u16,
        (0x8000 | ((b >> 48) & 0x3fff)) as u16,
        b & 0xffff_ffff_ffff
    )
}
