use crate::logrotate::local_timestamp_str;
use crate::metrics::{is_pid_alive, self_rss_bytes};
use crate::model::{DaemonStats, ProcStatus, RpcRequest, RpcResponse};
use crate::paths::{now_epoch_ms, write_atomic, PmPaths};
use crate::supervisor::{parse_signal_name, send_signal_to_proc, Supervisor};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

static SIG_PIPE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
static DAEMON_SHOULD_QUIT: AtomicBool = AtomicBool::new(false);
static DAEMON_GOT_SIGHUP: AtomicBool = AtomicBool::new(false);

extern "C" fn posix_signal_handler(sig: libc::c_int) {
    if sig == libc::SIGTERM || sig == libc::SIGINT {
        DAEMON_SHOULD_QUIT.store(true, Ordering::SeqCst);
    } else if sig == libc::SIGHUP {
        DAEMON_GOT_SIGHUP.store(true, Ordering::SeqCst);
    }
    let fd = SIG_PIPE_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = [sig as u8; 1];
        unsafe {
            let _ = libc::write(fd, byte.as_ptr() as *const libc::c_void, 1);
        }
    }
}

fn install_signal_handlers() -> Result<i32, String> {
    let mut fds = [0i32; 2];
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return Err("Failed creating signal self-pipe".to_string());
        }
        for &fd in &fds {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            let cflags = libc::fcntl(fd, libc::F_GETFD);
            libc::fcntl(fd, libc::F_SETFD, cflags | libc::FD_CLOEXEC);
        }
        SIG_PIPE_WRITE_FD.store(fds[1], Ordering::SeqCst);

        // Ignore SIGPIPE so broken client sockets never terminate the daemon
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);

        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = posix_signal_handler as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = libc::SA_RESTART | libc::SA_NOCLDSTOP;

        for &sig in &[libc::SIGCHLD, libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
    Ok(fds[0])
}

fn drain_pipe(fd: i32) {
    let mut buf = [0u8; 64];
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n <= 0 {
            break;
        }
    }
}

fn daemon_log(paths: &PmPaths, msg: &str) {
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.daemon_log_file)
    {
        let ts = local_timestamp_str(false);
        let _ = writeln!(f, "{ts}: PM3 log: {msg}");
    }
}

/// Runs the main zero-idle-CPU event-driven daemon loop (`pm3 __daemon`).
pub fn run_daemon_forever(paths: PmPaths) -> Result<(), String> {
    paths.ensure_dirs().map_err(|e| e.to_string())?;

    // Guard against duplicate daemon start
    if UnixStream::connect(&paths.daemon_sock).is_ok() {
        return Ok(());
    }
    let _ = fs::remove_file(&paths.daemon_sock);

    let listener = UnixListener::bind(&paths.daemon_sock)
        .map_err(|e| format!("Failed binding {}: {e}", paths.daemon_sock.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking failed: {e}"))?;

    // Set socket permissions to 0600 (owner-only security!)
    unsafe {
        if let Ok(cpath) = std::ffi::CString::new(paths.daemon_sock.to_string_lossy().as_bytes()) {
            libc::chmod(cpath.as_ptr(), 0o600);
        }
    }

    let my_pid = unsafe { libc::getpid() as u32 };
    write_atomic(&paths.daemon_pid_file, format!("{my_pid}\n").as_bytes())
        .map_err(|e| e.to_string())?;

    let sig_read_fd = install_signal_handlers()?;
    let mut supervisor = Supervisor::new(paths.clone());
    daemon_log(
        &paths,
        &format!("==============================================================================="),
    );
    daemon_log(
        &paths,
        &format!(
            "--- New PM3 Daemon booted (pid={my_pid}, home={}) ---",
            paths.home.display()
        ),
    );

    let listen_fd = listener.as_raw_fd();

    while !DAEMON_SHOULD_QUIT.load(Ordering::Relaxed) {
        // Reap any exited children and process timers before computing next sleep window
        supervisor.reap_children();
        if DAEMON_GOT_SIGHUP.swap(false, Ordering::Relaxed) {
            supervisor.run_logrotate_now();
        }
        supervisor.tick_timers_and_policies();

        let timeout_ms = supervisor.next_poll_timeout_ms();
        let mut pfds = [
            libc::pollfd {
                fd: listen_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: sig_read_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: supervisor.watcher.raw_fd().unwrap_or(-1),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let nfds = if pfds[2].fd >= 0 { 3 } else { 2 };

        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), nfds, timeout_ms) };
        if rc < 0 {
            // Interrupted by signal (EINTR) -> loop immediately handles SIGCHLD / SIGTERM
            continue;
        }

        if (pfds[1].revents & libc::POLLIN) != 0 {
            drain_pipe(sig_read_fd);
            supervisor.reap_children();
        }

        if (pfds[0].revents & libc::POLLIN) != 0 {
            while let Ok((stream, _addr)) = listener.accept() {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                if handle_client_connection(stream, &mut supervisor) {
                    DAEMON_SHOULD_QUIT.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }
    }

    daemon_log(&paths, "Stopping all processes and shutting down PM3 daemon...");
    supervisor.shutdown_all();
    let _ = fs::remove_file(&paths.daemon_sock);
    let _ = fs::remove_file(&paths.daemon_pid_file);
    Ok(())
}

/// Processes a single RPC request from a CLI client. Returns `true` if `KillDaemon` was requested.
fn handle_client_connection(mut stream: UnixStream, sup: &mut Supervisor) -> bool {
    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            return false;
        }
    }

    let req: RpcRequest = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(e) => {
            let resp = RpcResponse::Error {
                message: format!("Invalid RPC JSON: {e}"),
            };
            let _ = send_json_line(&mut stream, &resp);
            return false;
        }
    };

    let mut quit_after = false;
    let resp = match req {
        RpcRequest::Ping => RpcResponse::Ok {
            message: "pong".to_string(),
            procs: Vec::new(),
            stats: Some(collect_daemon_stats(sup)),
        },
        RpcRequest::DaemonStats => RpcResponse::Ok {
            message: "ok".to_string(),
            procs: Vec::new(),
            stats: Some(collect_daemon_stats(sup)),
        },
        RpcRequest::List => RpcResponse::Ok {
            message: "ok".to_string(),
            procs: sup.collect_proc_infos(None),
            stats: None,
        },
        RpcRequest::Describe { target } => {
            let ids = sup.resolve_targets(&target);
            if ids.is_empty() {
                RpcResponse::Error {
                    message: format!("Process or namespace '{target}' not found"),
                }
            } else {
                RpcResponse::Ok {
                    message: "ok".to_string(),
                    procs: sup.collect_proc_infos(Some(&ids)),
                    stats: None,
                }
            }
        }
        RpcRequest::Start {
            specs,
            force,
            update_env,
            env_profile,
        } => match sup.start_specs(specs, force, update_env, env_profile.as_deref()) {
            Ok(ids) => {
                daemon_log(&sup.paths, &format!("Started/updated pm_ids={ids:?}"));
                RpcResponse::Ok {
                    message: format!("Started {} process(es)", ids.len()),
                    procs: sup.collect_proc_infos(None),
                    stats: None,
                }
            }
            Err(e) => RpcResponse::Error { message: e },
        },
        RpcRequest::Stop { target } => {
            let ids = sup.resolve_targets(&target);
            if ids.is_empty() && !target.eq_ignore_ascii_case("all") {
                RpcResponse::Error {
                    message: format!("Process or namespace '{target}' not found"),
                }
            } else {
                for &id in &ids {
                    sup.stop_blocking_short(id);
                }
                daemon_log(&sup.paths, &format!("Stopped pm_ids={ids:?}"));
                RpcResponse::Ok {
                    message: format!("Stopped {} process(es)", ids.len()),
                    procs: sup.collect_proc_infos(None),
                    stats: None,
                }
            }
        }
        RpcRequest::Restart {
            target,
            update_env,
            caller_env,
            env_profile,
        } => {
            let ids = sup.resolve_targets(&target);
            if ids.is_empty() && !target.eq_ignore_ascii_case("all") {
                RpcResponse::Error {
                    message: format!("Process or namespace '{target}' not found"),
                }
            } else {
                let mut err_msg = None;
                for &id in &ids {
                    if let Some(mp) = sup.procs.get_mut(&id) {
                        if update_env {
                            for (k, v) in &caller_env {
                                if mp.spec.env.contains_key(k)
                                    || k.starts_with("NODE_")
                                    || k == "PORT"
                                {
                                    mp.spec.env.insert(k.clone(), v.clone());
                                }
                            }
                        }
                        mp.spec.apply_env_profile(env_profile.as_deref());
                    }
                    if let Err(e) = sup.restart_one(id) {
                        err_msg = Some(e);
                        break;
                    }
                }
                if let Some(e) = err_msg {
                    RpcResponse::Error { message: e }
                } else {
                    daemon_log(&sup.paths, &format!("Restarted pm_ids={ids:?}"));
                    RpcResponse::Ok {
                        message: format!("Restarted {} process(es)", ids.len()),
                        procs: sup.collect_proc_infos(None),
                        stats: None,
                    }
                }
            }
        }
        RpcRequest::Reload {
            target,
            update_env,
            caller_env,
            env_profile,
        } => {
            let ids = sup.resolve_targets(&target);
            if ids.is_empty() && !target.eq_ignore_ascii_case("all") {
                RpcResponse::Error {
                    message: format!("Process or namespace '{target}' not found"),
                }
            } else {
                match sup.reload_targets(&ids, update_env, &caller_env, env_profile.as_deref()) {
                    Ok(()) => {
                        daemon_log(&sup.paths, &format!("Reloaded pm_ids={ids:?}"));
                        RpcResponse::Ok {
                            message: format!("Reloaded {} process(es)", ids.len()),
                            procs: sup.collect_proc_infos(None),
                            stats: None,
                        }
                    }
                    Err(e) => RpcResponse::Error { message: e },
                }
            }
        }
        RpcRequest::Delete { target } => {
            let ids = sup.resolve_targets(&target);
            if ids.is_empty() && !target.eq_ignore_ascii_case("all") {
                RpcResponse::Error {
                    message: format!("Process or namespace '{target}' not found"),
                }
            } else {
                for &id in &ids {
                    sup.delete_one(id);
                }
                daemon_log(&sup.paths, &format!("Deleted pm_ids={ids:?}"));
                RpcResponse::Ok {
                    message: format!("Deleted {} process(es)", ids.len()),
                    procs: sup.collect_proc_infos(None),
                    stats: None,
                }
            }
        }
        RpcRequest::Scale { name, target_count } => match sup.scale_app(&name, &target_count) {
            Ok(new_total) => RpcResponse::Ok {
                message: format!("Scaled '{name}' to {new_total} instance(s)"),
                procs: sup.collect_proc_infos(None),
                stats: None,
            },
            Err(e) => RpcResponse::Error { message: e },
        },
        RpcRequest::Reset { target } => {
            let ids = sup.resolve_targets(&target);
            if ids.is_empty() && !target.eq_ignore_ascii_case("all") {
                RpcResponse::Error {
                    message: format!("Process '{target}' not found"),
                }
            } else {
                for id in ids {
                    if let Some(mp) = sup.procs.get_mut(&id) {
                        mp.restart_time = 0;
                        mp.unstable_restarts = 0;
                        mp.current_backoff_ms = 0;
                    }
                }
                RpcResponse::Ok {
                    message: "Reset restart metadata".to_string(),
                    procs: sup.collect_proc_infos(None),
                    stats: None,
                }
            }
        }
        RpcRequest::Signal { signal, target } => {
            let Some(sig_num) = parse_signal_name(&signal) else {
                let r = RpcResponse::Error {
                    message: format!("Unknown POSIX signal '{signal}'"),
                };
                let _ = send_json_line(&mut stream, &r);
                return false;
            };
            let ids = sup.resolve_targets(&target);
            if ids.is_empty() {
                RpcResponse::Error {
                    message: format!("Process '{target}' not found"),
                }
            } else {
                let mut sent = 0;
                for id in ids {
                    if let Some(mp) = sup.procs.get(&id) {
                        if mp.pid != 0 {
                            send_signal_to_proc(mp.pid, sig_num, false);
                            sent += 1;
                        }
                    }
                }
                RpcResponse::Ok {
                    message: format!("Sent {signal} to {sent} process(es)"),
                    procs: sup.collect_proc_infos(None),
                    stats: None,
                }
            }
        }
        RpcRequest::Flush { target } => {
            let count = sup.flush_logs(target.as_deref());
            RpcResponse::Ok {
                message: format!("Flushed {count} log file(s)"),
                procs: Vec::new(),
                stats: None,
            }
        }
        RpcRequest::ReloadLogs => {
            sup.run_logrotate_now();
            RpcResponse::Ok {
                message: "Reloaded logs and checked rotation".to_string(),
                procs: Vec::new(),
                stats: None,
            }
        }
        RpcRequest::Save { snapshot, force } => match sup.save_dump(snapshot.as_deref(), force) {
            Ok(saved_path) => {
                daemon_log(
                    &sup.paths,
                    &format!("Saved process list to {}", saved_path.display()),
                );
                RpcResponse::Ok {
                    message: format!("Successfully saved in {}", saved_path.display()),
                    procs: Vec::new(),
                    stats: None,
                }
            }
            Err(e) => RpcResponse::Error { message: e },
        },
        RpcRequest::Resurrect { path } => match sup.resurrect(path.as_deref()) {
            Ok((count, from)) => {
                daemon_log(
                    &sup.paths,
                    &format!("Resurrected {count} process(es) from {}", from.display()),
                );
                RpcResponse::Ok {
                    message: format!(
                        "Resurrected {count} process(es) from {}",
                        from.display()
                    ),
                    procs: sup.collect_proc_infos(None),
                    stats: None,
                }
            }
            Err(e) => RpcResponse::Error { message: e },
        },
        RpcRequest::KillDaemon => {
            daemon_log(
                &sup.paths,
                "Stopping all processes and shutting down PM3 daemon...",
            );
            sup.shutdown_all();
            let _ = fs::remove_file(&sup.paths.daemon_sock);
            let _ = fs::remove_file(&sup.paths.daemon_pid_file);
            quit_after = true;
            RpcResponse::Ok {
                message: "PM3 daemon stopped".to_string(),
                procs: Vec::new(),
                stats: None,
            }
        }
    };

    let _ = send_json_line(&mut stream, &resp);
    quit_after
}

fn collect_daemon_stats(sup: &Supervisor) -> DaemonStats {
    let online_count = sup
        .procs
        .values()
        .filter(|p| p.status == ProcStatus::Online)
        .count();
    DaemonStats {
        daemon_pid: unsafe { libc::getpid() as u32 },
        uptime_ms: now_epoch_ms().saturating_sub(sup.started_at_ms),
        rss_bytes: self_rss_bytes(),
        home_dir: sup.paths.home.to_string_lossy().into_owned(),
        managed_count: sup.procs.len(),
        online_count,
        logrotate_enabled: sup.logrotate_cfg.enabled,
        logrotate_max_size: sup.logrotate_cfg.max_size_bytes,
        logrotate_retain: sup.logrotate_cfg.retain,
        logrotate_compress: sup.logrotate_cfg.compress,
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn send_json_line<W: Write>(writer: &mut W, resp: &RpcResponse) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(resp)?;
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

// ============================================================================
// Client-Side IPC Helpers (Auto-Spawns Detached Background Daemon When Needed)
// ============================================================================

pub fn is_daemon_running(paths: &PmPaths) -> bool {
    if UnixStream::connect(&paths.daemon_sock).is_ok() {
        return true;
    }
    if let Ok(raw) = fs::read_to_string(&paths.daemon_pid_file) {
        if let Ok(pid) = raw.trim().parse::<u32>() {
            if is_pid_alive(pid) && paths.daemon_sock.exists() {
                return true;
            }
        }
    }
    false
}

pub fn ensure_daemon_running(paths: &PmPaths) -> Result<bool, String> {
    if is_daemon_running(paths) {
        return Ok(false);
    }
    paths.ensure_dirs().map_err(|e| e.to_string())?;
    let exe = env::current_exe().map_err(|e| format!("Cannot resolve pm3 binary path: {e}"))?;
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.daemon_log_file)
        .map_err(|e| format!("Cannot open {}: {e}", paths.daemon_log_file.display()))?;
    let log_err = log_file
        .try_clone()
        .map_err(|e| format!("Cannot clone daemon log handle: {e}"))?;

    let mut cmd = Command::new(exe);
    cmd.arg("__daemon")
        .env("PM2_HOME", &paths.home)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));

    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }

    cmd.spawn()
        .map_err(|e| format!("Failed spawning PM3 daemon: {e}"))?;

    // Wait up to 3s for daemon Unix socket to come online
    for _ in 0..150 {
        if UnixStream::connect(&paths.daemon_sock).is_ok() {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(format!(
        "Timed out waiting for PM3 daemon socket at {}",
        paths.daemon_sock.display()
    ))
}

pub fn rpc_call(paths: &PmPaths, req: &RpcRequest, autostart: bool) -> Result<RpcResponse, String> {
    if autostart {
        let _ = ensure_daemon_running(paths)?;
    }
    let mut stream = UnixStream::connect(&paths.daemon_sock).map_err(|_| {
        "PM3 daemon is not running (run any start/resurrect/ping command to launch it)".to_string()
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut payload = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .map_err(|e| format!("Failed sending RPC request: {e}"))?;
    stream.flush().ok();

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader
        .read_line(&mut resp_line)
        .map_err(|e| format!("Failed reading daemon response: {e}"))?;
    serde_json::from_str(&resp_line)
        .map_err(|e| format!("Invalid daemon response JSON: {e}"))
}
