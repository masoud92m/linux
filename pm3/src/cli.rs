use crate::backup::{
    create_portable_backup, read_module_conf, restore_portable_backup, set_conf_key, unset_conf_key,
};
use crate::config::{
    discover_default_ecosystem, is_ecosystem_path, load_dotenv_file, load_ecosystem_file,
};
use crate::daemon::{ensure_daemon_running, is_daemon_running, rpc_call};
use crate::model::{
    format_bytes, parse_byte_size, parse_duration_ms, AppSpec, ExecMode, RpcRequest, RpcResponse,
};
use crate::ops::{
    execute_deploy, generate_ecosystem_template, generate_shell_completion,
    generate_system_logrotate, print_diagnostic_report, remove_startup, setup_startup,
    takeover_from_pm2,
};
use crate::paths::PmPaths;
use crate::serve::{base64_encode, run_static_server, ServeConfig};
use crate::tui::{print_describe, print_proc_table, run_monit_tui, stream_logs, LogSource};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub fn run_cli(args: Vec<String>) -> Result<(), String> {
    let paths = PmPaths::resolve();

    if args.is_empty() {
        print_help();
        return Ok(());
    }

    // Internal background worker entrypoints
    if args[0] == "__daemon" {
        return crate::daemon::run_daemon_forever(paths);
    }
    if args[0] == "__serve-worker" {
        return run_serve_worker(&args[1..]);
    }

    let sub = args[0].as_str();
    let rest = &args[1..];

    match sub {
        "-h" | "--help" | "help" => {
            print_help();
            Ok(())
        }
        "-v" | "-V" | "--version" | "version" => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "start" | "startOrRestart" | "startOrReload" => cmd_start(&paths, rest),
        "stop" => cmd_target_action(&paths, "stop", rest),
        "restart" => cmd_restart_or_reload(&paths, false, rest),
        "reload" | "gracefulReload" => cmd_restart_or_reload(&paths, true, rest),
        "delete" | "del" => cmd_target_action(&paths, "delete", rest),
        "scale" => {
            if rest.len() < 2 {
                return Err("Usage: pm3 scale <app_name> <number|+N|-N|max>".into());
            }
            let resp = rpc_call(
                &paths,
                &RpcRequest::Scale {
                    name: rest[0].clone(),
                    target_count: rest[1].clone(),
                },
                true,
            )?;
            handle_table_response(resp)
        }
        "reset" => {
            let target = rest.first().ok_or("Usage: pm3 reset <id|name|all>")?;
            let resp = rpc_call(
                &paths,
                &RpcRequest::Reset {
                    target: target.clone(),
                },
                true,
            )?;
            handle_table_response(resp)
        }
        "sendSignal" | "signal" => {
            if rest.len() < 2 {
                return Err("Usage: pm3 sendSignal <SIGNAL> <id|name>".into());
            }
            let resp = rpc_call(
                &paths,
                &RpcRequest::Signal {
                    signal: rest[0].clone(),
                    target: rest[1].clone(),
                },
                true,
            )?;
            match resp {
                RpcResponse::Ok { message, .. } => {
                    println!("[PM3] {message}");
                    Ok(())
                }
                RpcResponse::Error { message } => Err(message),
            }
        }
        "list" | "ls" | "l" | "status" => {
            if !is_daemon_running(&paths) {
                print_proc_table(&[]);
                return Ok(());
            }
            let resp = rpc_call(&paths, &RpcRequest::List, false)?;
            handle_table_response(resp)
        }
        "jlist" => {
            let procs = if is_daemon_running(&paths) {
                match rpc_call(&paths, &RpcRequest::List, false)? {
                    RpcResponse::Ok { procs, .. } => procs,
                    RpcResponse::Error { message } => return Err(message),
                }
            } else {
                Vec::new()
            };
            let arr: Vec<_> = procs.iter().map(|p| p.to_pm2_jlist_value()).collect();
            println!(
                "{}",
                serde_json::to_string(&arr).unwrap_or_else(|_| "[]".into())
            );
            Ok(())
        }
        "prettylist" => {
            let procs = if is_daemon_running(&paths) {
                match rpc_call(&paths, &RpcRequest::List, false)? {
                    RpcResponse::Ok { procs, .. } => procs,
                    RpcResponse::Error { message } => return Err(message),
                }
            } else {
                Vec::new()
            };
            let arr: Vec<_> = procs.iter().map(|p| p.to_pm2_jlist_value()).collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".into())
            );
            Ok(())
        }
        "describe" | "desc" | "show" | "info" => {
            let target = rest.first().ok_or("Usage: pm3 describe <id|name>")?;
            match rpc_call(
                &paths,
                &RpcRequest::Describe {
                    target: target.clone(),
                },
                true,
            )? {
                RpcResponse::Ok { procs, .. } => {
                    for p in &procs {
                        print_describe(p);
                    }
                    Ok(())
                }
                RpcResponse::Error { message } => Err(message),
            }
        }
        "env" => {
            let target = rest.first().ok_or("Usage: pm3 env <id|name>")?;
            match rpc_call(
                &paths,
                &RpcRequest::Describe {
                    target: target.clone(),
                },
                true,
            )? {
                RpcResponse::Ok { procs, .. } => {
                    for p in &procs {
                        for (k, v) in &p.env {
                            println!("{k}: {v}");
                        }
                    }
                    Ok(())
                }
                RpcResponse::Error { message } => Err(message),
            }
        }
        "pid" => {
            if !is_daemon_running(&paths) {
                return Ok(());
            }
            let target = rest.first().map(String::as_str).unwrap_or("all");
            let req = if target == "all" {
                RpcRequest::List
            } else {
                RpcRequest::Describe {
                    target: target.to_string(),
                }
            };
            if let Ok(RpcResponse::Ok { procs, .. }) = rpc_call(&paths, &req, false) {
                for p in procs {
                    if p.pid != 0 {
                        println!("{}", p.pid);
                    }
                }
            }
            Ok(())
        }
        "id" => {
            let name = rest.first().ok_or("Usage: pm3 id <name>")?;
            if is_daemon_running(&paths) {
                if let Ok(RpcResponse::Ok { procs, .. }) = rpc_call(
                    &paths,
                    &RpcRequest::Describe {
                        target: name.clone(),
                    },
                    false,
                ) {
                    let ids: Vec<u32> = procs.into_iter().map(|p| p.pm_id).collect();
                    println!("{ids:?}");
                }
            } else {
                println!("[]");
            }
            Ok(())
        }
        "monit" | "m" => run_monit_tui(&paths),
        "logs" | "log" => cmd_logs(&paths, rest),
        "flush" => {
            let target = rest.first().cloned();
            if is_daemon_running(&paths) {
                match rpc_call(&paths, &RpcRequest::Flush { target }, false)? {
                    RpcResponse::Ok { message, .. } => println!("[PM3] {message}"),
                    RpcResponse::Error { message } => return Err(message),
                }
            } else {
                // Offline flush directly on `~/.pm2/logs/*.log`
                let mut n = 0usize;
                if let Ok(rd) = fs::read_dir(&paths.logs_dir) {
                    for e in rd.flatten() {
                        let p = e.path();
                        if p.extension().and_then(|s| s.to_str()) == Some("log") {
                            if fs::OpenOptions::new()
                                .write(true)
                                .open(&p)
                                .and_then(|f| f.set_len(0))
                                .is_ok()
                            {
                                n += 1;
                            }
                        }
                    }
                }
                println!("[PM3] Flushed {n} log file(s) in {}", paths.logs_dir.display());
            }
            Ok(())
        }
        "reloadLogs" => {
            match rpc_call(&paths, &RpcRequest::ReloadLogs, true)? {
                RpcResponse::Ok { message, .. } => println!("[PM3] {message}"),
                RpcResponse::Error { message } => return Err(message),
            }
            Ok(())
        }
        "save" | "dump" => {
            let force = rest.iter().any(|a| a == "--force" || a == "-f");
            let snapshot = find_flag_value(rest, &["--snapshot", "-s"]);
            match rpc_call(&paths, &RpcRequest::Save { snapshot, force }, true)? {
                RpcResponse::Ok { message, .. } => {
                    println!("[PM3] Saving current process list...");
                    println!("[PM3] {message}");
                    Ok(())
                }
                RpcResponse::Error { message } => Err(message),
            }
        }
        "resurrect" => {
            let custom = rest
                .first()
                .filter(|s| !s.starts_with('-'))
                .map(PathBuf::from);
            println!("[PM3] Resurrecting processes...");
            let resp = rpc_call(&paths, &RpcRequest::Resurrect { path: custom }, true)?;
            match resp {
                RpcResponse::Ok { message, procs, .. } => {
                    println!("[PM3] {message}");
                    print_proc_table(&procs);
                    Ok(())
                }
                RpcResponse::Error { message } => Err(message),
            }
        }
        "cleardump" => {
            let clear_bak = rest.iter().any(|a| a == "--all");
            if paths.dump_file.exists() {
                if !clear_bak {
                    let _ = fs::copy(&paths.dump_file, &paths.dump_bak_file);
                }
                let _ = fs::remove_file(&paths.dump_file);
            }
            if clear_bak && paths.dump_bak_file.exists() {
                let _ = fs::remove_file(&paths.dump_bak_file);
            }
            println!("[PM3] Cleared dump file ({})", paths.dump_file.display());
            Ok(())
        }
        "backup" => cmd_backup(&paths, rest),
        "takeover" | "import-pm2" => {
            let kill_pm2 = rest.iter().any(|a| a == "--kill-pm2" || a == "--stop-pm2");
            let msg = takeover_from_pm2(&paths, kill_pm2)?;
            println!("{msg}");
            Ok(())
        }
        "startup" => {
            let platform = rest.first().filter(|s| !s.starts_with('-')).map(String::as_str);
            let user = find_flag_value(rest, &["-u", "--user-name"]);
            let hp = find_flag_value(rest, &["--hp", "--home-path"]);
            let user_mode = rest.iter().any(|a| a == "--user");
            let out = setup_startup(platform, user.as_deref(), hp.as_deref(), user_mode, &paths)?;
            println!("{out}");
            Ok(())
        }
        "unstartup" => {
            let user_mode = rest.iter().any(|a| a == "--user");
            let user = find_flag_value(rest, &["-u", "--user-name"]);
            let out = remove_startup(user_mode, user.as_deref())?;
            println!("{out}");
            Ok(())
        }
        "logrotate" => {
            let out = generate_system_logrotate(&paths)?;
            println!("{out}");
            Ok(())
        }
        "deploy" => {
            if rest.is_empty() {
                return Err(
                    "Usage: pm3 deploy [ecosystem.config.js] <environment> [setup|update|revert|curr|prev|list|exec]"
                        .into(),
                );
            }
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let (cfg_path, env_idx) = if Path::new(&rest[0]).is_file() {
                (PathBuf::from(&rest[0]), 1)
            } else if let Some(found) = discover_default_ecosystem(&cwd) {
                (found, 0)
            } else {
                return Err("Could not find ecosystem config file in current directory".into());
            };
            let env_name = rest
                .get(env_idx)
                .ok_or("Missing deploy <environment> name (e.g. production)")?;
            let action = rest
                .get(env_idx + 1)
                .map(String::as_str)
                .unwrap_or("update");
            let extra = if rest.len() > env_idx + 2 {
                &rest[env_idx + 2..]
            } else {
                &[]
            };
            execute_deploy(&cfg_path, env_name, action, extra)
        }
        "init" | "ecosystem" => {
            let mode = rest.first().map(String::as_str).unwrap_or("full");
            let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let created = generate_ecosystem_template(mode, &cwd)?;
            println!("[PM3] Generated {}", created.display());
            Ok(())
        }
        "serve" => cmd_serve(&paths, rest),
        "set" => {
            if rest.len() < 2 {
                return Err(
                    "Usage: pm3 set <module:key> <value> (e.g. pm3 set pm2-logrotate:max_size 20M)"
                        .into(),
                );
            }
            set_conf_key(&paths, &rest[0], &rest[1])?;
            println!("[PM3] Set {} = {} in {}", rest[0], rest[1], paths.module_conf_file.display());
            if is_daemon_running(&paths) {
                let _ = rpc_call(&paths, &RpcRequest::ReloadLogs, false);
            }
            Ok(())
        }
        "unset" => {
            let key = rest.first().ok_or("Usage: pm3 unset <module:key>")?;
            let removed = unset_conf_key(&paths, key)?;
            println!("[PM3] Unset {key}: removed={removed}");
            Ok(())
        }
        "get" | "conf" => {
            let conf = read_module_conf(&paths);
            if let Some(filter) = rest.first() {
                if let Some((m, k)) = filter.split_once(':').or_else(|| filter.split_once('.')) {
                    let v = conf
                        .get(m)
                        .and_then(|sec| sec.get(k))
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    println!("{v}");
                } else {
                    let v = conf.get(filter).cloned().unwrap_or(serde_json::Value::Null);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&v).unwrap_or_default()
                    );
                }
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&conf).unwrap_or_default()
                );
            }
            Ok(())
        }
        "ping" => {
            let t0 = Instant::now();
            let spawned = ensure_daemon_running(&paths)?;
            match rpc_call(&paths, &RpcRequest::Ping, false)? {
                RpcResponse::Ok {
                    stats: Some(st), ..
                } => {
                    let us = t0.elapsed().as_micros();
                    println!(
                        "[PM3] Pong! Daemon PID={} RSS={} latency={}µs{}",
                        st.daemon_pid,
                        format_bytes(st.rss_bytes),
                        us,
                        if spawned { " (cold-started)" } else { "" }
                    );
                    Ok(())
                }
                RpcResponse::Ok { message, .. } => {
                    println!("[PM3] {message}");
                    Ok(())
                }
                RpcResponse::Error { message } => Err(message),
            }
        }
        "report" => {
            print_diagnostic_report(&paths);
            Ok(())
        }
        "update" | "updatePM2" | "updatePM3" => {
            if is_daemon_running(&paths) {
                println!("[PM3] Saving in-memory processes & reloading PM3 daemon...");
                let _ = rpc_call(
                    &paths,
                    &RpcRequest::Save {
                        snapshot: None,
                        force: true,
                    },
                    false,
                );
                let _ = rpc_call(&paths, &RpcRequest::KillDaemon, false);
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            ensure_daemon_running(&paths)?;
            let resp = rpc_call(&paths, &RpcRequest::Resurrect { path: None }, false)?;
            handle_table_response(resp)
        }
        "kill" => {
            if is_daemon_running(&paths) {
                match rpc_call(&paths, &RpcRequest::KillDaemon, false)? {
                    RpcResponse::Ok { message, .. } => println!("[PM3] {message}"),
                    RpcResponse::Error { message } => return Err(message),
                }
            } else {
                println!("[PM3] Daemon is already stopped");
            }
            Ok(())
        }
        "completion" => {
            let sh = rest.first().map(String::as_str).unwrap_or("fish");
            println!("{}", generate_shell_completion(sh)?);
            Ok(())
        }
        other => {
            // Convenience: if user passes an existing file `pm3 ecosystem.config.js` directly
            if Path::new(other).is_file() {
                return cmd_start(&paths, &args);
            }
            Err(format!(
                "Unknown command '{other}'. Run `pm3 --help` for usage."
            ))
        }
    }
}

fn cmd_start(paths: &PmPaths, args: &[String]) -> Result<(), String> {
    let mut target: Option<String> = None;
    let mut script_args: Vec<String> = Vec::new();
    let mut name: Option<String> = None;
    let mut namespace: Option<String> = None;
    let mut instances: Option<i32> = None;
    let mut exec_mode: Option<ExecMode> = None;
    let mut interpreter: Option<String> = None;
    let mut interpreter_args: Vec<String> = Vec::new();
    let mut cwd_opt: Option<PathBuf> = None;
    let mut out_file: Option<PathBuf> = None;
    let mut err_file: Option<PathBuf> = None;
    let mut log_file: Option<PathBuf> = None;
    let mut pid_file: Option<PathBuf> = None;
    let mut merge_logs: Option<bool> = None;
    let mut log_date_format: Option<String> = None;
    let mut log_type_json = false;
    let mut autorestart = true;
    let mut watch_paths: Option<Vec<PathBuf>> = None;
    let mut ignore_watch: Vec<String> = Vec::new();
    let mut max_mem: Option<u64> = None;
    let mut cron_restart: Option<String> = None;
    let mut restart_delay: Option<u64> = None;
    let mut exp_backoff: Option<u64> = None;
    let mut max_restarts: Option<u32> = None;
    let mut min_uptime: Option<u64> = None;
    let mut kill_timeout: Option<u64> = None;
    let mut env_profile: Option<String> = None;
    let mut env_files: Vec<PathBuf> = Vec::new();
    let mut only_filter: Option<Vec<String>> = None;
    let mut uid: Option<u32> = None;
    let mut gid: Option<u32> = None;
    let mut force = false;
    let mut update_env = false;
    let mut attach = false;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            script_args.extend(args[i + 1..].iter().cloned());
            break;
        }
        match a {
            "-n" | "--name" => {
                i += 1;
                name = args.get(i).cloned();
            }
            "--namespace" => {
                i += 1;
                namespace = args.get(i).cloned();
            }
            "-i" | "--instances" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    instances = Some(if v.eq_ignore_ascii_case("max") || v == "0" {
                        0
                    } else {
                        v.parse::<i32>().unwrap_or(1)
                    });
                }
            }
            "--exec-mode" => {
                i += 1;
                exec_mode = args.get(i).map(|s| ExecMode::parse(s));
            }
            "--interpreter" => {
                i += 1;
                interpreter = args.get(i).cloned();
            }
            "--node-args" | "--interpreter-args" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    interpreter_args.extend(crate::config::shell_split(v));
                }
            }
            "--cwd" => {
                i += 1;
                cwd_opt = args.get(i).map(PathBuf::from);
            }
            "-o" | "--output" => {
                i += 1;
                out_file = args.get(i).map(PathBuf::from);
            }
            "-e" | "--error" => {
                i += 1;
                err_file = args.get(i).map(PathBuf::from);
            }
            "-l" | "--log" => {
                i += 1;
                log_file = args.get(i).map(PathBuf::from);
            }
            "-p" | "--pid" => {
                i += 1;
                pid_file = args.get(i).map(PathBuf::from);
            }
            "--merge-logs" | "--combine-logs" => merge_logs = Some(true),
            "--no-merge-logs" => merge_logs = Some(false),
            "--time" => log_date_format = Some("YYYY-MM-DD HH:mm:ss".into()),
            "--log-date-format" => {
                i += 1;
                log_date_format = args.get(i).cloned();
            }
            "--log-type" => {
                i += 1;
                if args
                    .get(i)
                    .map(|s| s.eq_ignore_ascii_case("json"))
                    .unwrap_or(false)
                {
                    log_type_json = true;
                }
            }
            "--no-autorestart" | "--no-daemon-restart" => autorestart = false,
            "--watch" => {
                if args
                    .get(i + 1)
                    .map(|nx| !nx.starts_with('-') && Path::new(nx).exists() && target.is_some())
                    .unwrap_or(false)
                {
                    i += 1;
                    watch_paths
                        .get_or_insert_with(Vec::new)
                        .push(PathBuf::from(&args[i]));
                } else {
                    watch_paths.get_or_insert_with(Vec::new);
                }
            }
            "--ignore-watch" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    ignore_watch.extend(crate::config::shell_split(v));
                }
            }
            "--max-memory-restart" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    max_mem = Some(
                        parse_byte_size(v)
                            .ok_or_else(|| format!("Invalid --max-memory-restart '{v}'"))?,
                    );
                }
            }
            "-c" | "--cron" | "--cron-restart" => {
                i += 1;
                cron_restart = args.get(i).cloned();
            }
            "--restart-delay" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    restart_delay = parse_duration_ms(v);
                }
            }
            "--exp-backoff-restart-delay" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    exp_backoff = parse_duration_ms(v);
                }
            }
            "--max-restarts" => {
                i += 1;
                max_restarts = args.get(i).and_then(|v| v.parse().ok());
            }
            "--min-uptime" => {
                i += 1;
                min_uptime = args.get(i).and_then(|v| parse_duration_ms(v));
            }
            "--kill-timeout" => {
                i += 1;
                kill_timeout = args.get(i).and_then(|v| parse_duration_ms(v));
            }
            "--env" => {
                i += 1;
                env_profile = args.get(i).cloned();
            }
            "--env-file" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    env_files.push(PathBuf::from(v));
                }
            }
            "--only" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    only_filter = Some(v.split(',').map(|s| s.trim().to_string()).collect());
                }
            }
            "--uid" => {
                i += 1;
                uid = args.get(i).and_then(|v| v.parse().ok());
            }
            "--gid" => {
                i += 1;
                gid = args.get(i).and_then(|v| v.parse().ok());
            }
            "-f" | "--force" => force = true,
            "--update-env" => update_env = true,
            "--attach" => attach = true,
            other if !other.starts_with('-') && target.is_none() => {
                target = Some(other.to_string());
            }
            other => {
                if target.is_some() {
                    script_args.push(other.to_string());
                } else {
                    return Err(format!("Unrecognized flag '{other}'"));
                }
            }
        }
        i += 1;
    }

    let cur_dir = cwd_opt
        .clone()
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    // If no target given, auto-discover `ecosystem.config.*` in current directory
    let target_str = match target {
        Some(t) => t,
        None => {
            if let Some(found) = discover_default_ecosystem(&cur_dir) {
                found.to_string_lossy().into_owned()
            } else {
                return Err(
                    "Missing <script|ecosystem.config.js|id|name>. Run `pm3 --help` for usage."
                        .into(),
                );
            }
        }
    };

    // Check if user wants to start an existing stopped process by id/name/all
    let target_path = Path::new(&target_str);
    if !target_path.exists() && is_daemon_running(paths) {
        if target_str.eq_ignore_ascii_case("all") || target_str.parse::<u32>().is_ok() {
            let resp = rpc_call(
                paths,
                &RpcRequest::Restart {
                    target: target_str,
                    update_env,
                    caller_env: env::vars().collect(),
                    env_profile,
                },
                false,
            )?;
            return handle_table_response(resp);
        }
        if let Ok(RpcResponse::Ok { procs, .. }) = rpc_call(
            paths,
            &RpcRequest::Describe {
                target: target_str.clone(),
            },
            false,
        ) {
            if !procs.is_empty() && !force {
                let resp = rpc_call(
                    paths,
                    &RpcRequest::Restart {
                        target: target_str,
                        update_env,
                        caller_env: env::vars().collect(),
                        env_profile,
                    },
                    false,
                )?;
                return handle_table_response(resp);
            }
        }
    }

    // Build AppSpec list from either Ecosystem config file or CLI script
    let mut specs = if target_path.is_file() && is_ecosystem_path(target_path) {
        let mut eco = load_ecosystem_file(target_path)?;
        if let Some(ref allow) = only_filter {
            eco.apps.retain(|a| allow.contains(&a.name));
        }
        eco.apps
    } else {
        let mut sp = AppSpec {
            cwd: cur_dir.clone(),
            script: target_str.clone(),
            name: name.clone().unwrap_or_else(|| {
                let tok = crate::config::shell_split(&target_str)
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| target_str.clone());
                Path::new(&tok)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("app")
                    .to_string()
            }),
            ..AppSpec::default()
        };
        // Inherit current caller environment variables so child sees active PATH/VIRTUAL_ENV/etc.
        for (k, v) in env::vars() {
            sp.env.insert(k, v);
        }
        vec![sp]
    };

    // Apply CLI overrides across specs
    let mut extra_dotenv = BTreeMap::new();
    for ef in &env_files {
        for (k, v) in load_dotenv_file(ef)? {
            extra_dotenv.insert(k, v);
        }
    }

    let is_single_spec = specs.len() == 1;
    for sp in &mut specs {
        for (k, v) in &extra_dotenv {
            sp.env.insert(k.clone(), v.clone());
        }
        if let Some(ref n) = name {
            if is_single_spec {
                sp.name = n.clone();
            }
        }
        if let Some(ref ns) = namespace {
            sp.namespace = ns.clone();
        }
        if let Some(inst) = instances {
            sp.instances = inst;
            if inst != 1 && exec_mode.is_none() {
                sp.exec_mode = ExecMode::Cluster;
            }
        }
        if let Some(m) = exec_mode {
            sp.exec_mode = m;
        }
        if let Some(ref interp) = interpreter {
            sp.interpreter = interp.clone();
        }
        if !interpreter_args.is_empty() {
            sp.interpreter_args = interpreter_args.clone();
        }
        if !script_args.is_empty() {
            sp.args.extend(script_args.iter().cloned());
        }
        if let Some(ref c) = cwd_opt {
            sp.cwd = c.clone();
        }
        if let Some(ref o) = out_file {
            sp.out_log_path = Some(o.clone());
        }
        if let Some(ref e) = err_file {
            sp.err_log_path = Some(e.clone());
        }
        if let Some(ref l) = log_file {
            sp.combined_log_path = Some(l.clone());
        }
        if let Some(ref p) = pid_file {
            sp.pid_path = Some(p.clone());
        }
        if let Some(ml) = merge_logs {
            sp.merge_logs = ml;
        }
        if let Some(ref fmt) = log_date_format {
            sp.log_date_format = Some(fmt.clone());
        }
        if log_type_json {
            sp.log_type_json = true;
        }
        if !autorestart {
            sp.autorestart = false;
        }
        if let Some(ref wp) = watch_paths {
            sp.watch = if wp.is_empty() {
                vec![sp.cwd.clone()]
            } else {
                wp.clone()
            };
        }
        if !ignore_watch.is_empty() {
            sp.ignore_watch.extend(ignore_watch.iter().cloned());
        }
        if let Some(mm) = max_mem {
            sp.max_memory_restart = Some(mm);
        }
        if let Some(ref cr) = cron_restart {
            sp.cron_restart = Some(cr.clone());
        }
        if let Some(rd) = restart_delay {
            sp.restart_delay_ms = rd;
        }
        if let Some(eb) = exp_backoff {
            sp.exp_backoff_restart_delay_ms = eb;
        }
        if let Some(mr) = max_restarts {
            sp.max_restarts = mr;
        }
        if let Some(mu) = min_uptime {
            sp.min_uptime_ms = mu;
        }
        if let Some(kt) = kill_timeout {
            sp.kill_timeout_ms = kt;
        }
        if let Some(u) = uid {
            sp.uid = Some(u);
        }
        if let Some(g) = gid {
            sp.gid = Some(g);
        }
    }

    let first_name = specs.first().map(|s| s.name.clone());
    let resp = rpc_call(
        paths,
        &RpcRequest::Start {
            specs,
            force,
            update_env,
            env_profile,
        },
        true,
    )?;
    handle_table_response(resp)?;

    if attach {
        if let Some(n) = first_name {
            return cmd_logs(paths, &[n]);
        }
    }
    Ok(())
}

fn cmd_target_action(paths: &PmPaths, action: &str, args: &[String]) -> Result<(), String> {
    let target = args
        .first()
        .ok_or_else(|| format!("Usage: pm3 {action} <id|name|namespace|all|ecosystem.config.js>"))?;

    let p = Path::new(target);
    if p.is_file() && is_ecosystem_path(p) {
        let eco = load_ecosystem_file(p)?;
        let mut last_resp = None;
        for app in eco.apps {
            let req = if action == "stop" {
                RpcRequest::Stop { target: app.name }
            } else {
                RpcRequest::Delete { target: app.name }
            };
            last_resp = Some(rpc_call(paths, &req, true)?);
        }
        if let Some(r) = last_resp {
            return handle_table_response(r);
        }
        return Ok(());
    }

    let req = if action == "stop" {
        RpcRequest::Stop {
            target: target.clone(),
        }
    } else {
        RpcRequest::Delete {
            target: target.clone(),
        }
    };
    handle_table_response(rpc_call(paths, &req, true)?)
}

fn cmd_restart_or_reload(paths: &PmPaths, reload: bool, args: &[String]) -> Result<(), String> {
    let mut target: Option<String> = None;
    let mut update_env = false;
    let mut env_profile: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--update-env" => update_env = true,
            "--env" => {
                i += 1;
                env_profile = args.get(i).cloned();
            }
            other if !other.starts_with('-') && target.is_none() => {
                target = Some(other.to_string());
            }
            _ => {}
        }
        i += 1;
    }
    let target_str = target.unwrap_or_else(|| "all".to_string());
    let p = Path::new(&target_str);
    if p.is_file() && is_ecosystem_path(p) {
        let eco = load_ecosystem_file(p)?;
        return handle_table_response(rpc_call(
            paths,
            &RpcRequest::Start {
                specs: eco.apps,
                force: false,
                update_env: true,
                env_profile,
            },
            true,
        )?);
    }

    let caller_env: BTreeMap<String, String> = if update_env {
        env::vars().collect()
    } else {
        BTreeMap::new()
    };
    let req = if reload {
        RpcRequest::Reload {
            target: target_str,
            update_env,
            caller_env,
            env_profile,
        }
    } else {
        RpcRequest::Restart {
            target: target_str,
            update_env,
            caller_env,
            env_profile,
        }
    };
    handle_table_response(rpc_call(paths, &req, true)?)
}

fn cmd_logs(paths: &PmPaths, args: &[String]) -> Result<(), String> {
    let mut filter: Option<String> = None;
    let mut lines: usize = 15;
    let mut only_err = false;
    let mut only_out = false;
    let mut raw = false;
    let mut json_out = false;
    let mut timestamp = false;
    let mut nostream = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--lines" | "-n" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    lines = v.parse().unwrap_or(15);
                }
            }
            "--err" => only_err = true,
            "--out" => only_out = true,
            "--raw" => raw = true,
            "--json" => json_out = true,
            "--timestamp" => timestamp = true,
            "--nostream" => nostream = true,
            other if !other.starts_with('-') && filter.is_none() => {
                filter = Some(other.to_string());
            }
            _ => {}
        }
        i += 1;
    }

    let mut sources: Vec<LogSource> = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();

    if is_daemon_running(paths) {
        let req = match filter.as_deref() {
            None | Some("all") => RpcRequest::List,
            Some(t) => RpcRequest::Describe {
                target: t.to_string(),
            },
        };
        if let Ok(RpcResponse::Ok { procs, .. }) = rpc_call(paths, &req, false) {
            for p in procs {
                let lbl = format!("{}|{}", p.pm_id, p.name);
                if !only_err && seen_paths.insert(p.pm_out_log_path.clone()) {
                    sources.push(LogSource {
                        label: lbl.clone(),
                        is_err: false,
                        path: PathBuf::from(&p.pm_out_log_path),
                    });
                }
                if !only_out && seen_paths.insert(p.pm_err_log_path.clone()) {
                    sources.push(LogSource {
                        label: lbl,
                        is_err: true,
                        path: PathBuf::from(&p.pm_err_log_path),
                    });
                }
            }
        }
    }

    // Even if daemon is offline or target is a historical PM2 log file in `~/.pm2/logs/`!
    if sources.is_empty() {
        if let Ok(rd) = fs::read_dir(&paths.logs_dir) {
            let mut files: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("log"))
                .collect();
            files.sort();
            for p in files {
                let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                let is_err = fname.ends_with("-error.log") || fname.contains("-error-");
                if (only_err && !is_err) || (only_out && is_err) {
                    continue;
                }
                let stem = fname
                    .trim_end_matches("-error.log")
                    .trim_end_matches("-out.log")
                    .trim_end_matches(".log");
                if let Some(ref f) = filter {
                    if !f.eq_ignore_ascii_case("all") && stem != f && !fname.starts_with(f) {
                        continue;
                    }
                }
                sources.push(LogSource {
                    label: stem.to_string(),
                    is_err,
                    path: p,
                });
            }
        }
    }

    stream_logs(&sources, lines, raw, json_out, timestamp, nostream);
    Ok(())
}

fn cmd_backup(paths: &PmPaths, args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).unwrap_or("create");
    match action {
        "create" | "export" => {
            if is_daemon_running(paths) {
                let _ = rpc_call(
                    paths,
                    &RpcRequest::Save {
                        snapshot: None,
                        force: false,
                    },
                    false,
                );
            }
            let out_path = args
                .get(1)
                .filter(|s| !s.starts_with('-'))
                .map(PathBuf::from);
            let include_logs = !args.iter().any(|a| a == "--no-logs");
            let archive = create_portable_backup(paths, out_path.as_deref(), include_logs)?;
            let sz = fs::metadata(&archive).map(|m| m.len()).unwrap_or(0);
            println!(
                "[PM3] Created portable backup archive: {} ({})",
                archive.display(),
                format_bytes(sz)
            );
            Ok(())
        }
        "list" | "ls" => {
            println!("Backups in {}:", paths.backups_dir.display());
            if let Ok(rd) = fs::read_dir(&paths.backups_dir) {
                let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
                entries.sort();
                if entries.is_empty() {
                    println!("  (none)");
                }
                for p in entries {
                    let sz = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    println!("  - {} ({})", p.display(), format_bytes(sz));
                }
            }
            Ok(())
        }
        "restore" | "import" => {
            let file = args
                .get(1)
                .ok_or("Usage: pm3 backup restore <archive.pm3bak.gz> [--resurrect]")?;
            let restore_logs = !args.iter().any(|a| a == "--no-logs");
            let bundle = restore_portable_backup(paths, Path::new(file), restore_logs)?;
            println!(
                "[PM3] Restored backup from host '{}' (created_at={}) into {}",
                bundle.hostname,
                bundle.created_at_ms,
                paths.home.display()
            );
            if args.iter().any(|a| a == "--resurrect") {
                let resp = rpc_call(paths, &RpcRequest::Resurrect { path: None }, true)?;
                handle_table_response(resp)?;
            }
            Ok(())
        }
        other => Err(format!(
            "Unknown backup action '{other}' (expected create, list, or restore)"
        )),
    }
}

fn cmd_serve(paths: &PmPaths, args: &[String]) -> Result<(), String> {
    let mut dir = PathBuf::from(".");
    let mut port: u16 = 8080;
    let mut host = String::from("0.0.0.0");
    let mut spa = false;
    let mut name: Option<String> = None;
    let mut auth_user: Option<String> = None;
    let mut auth_pass: Option<String> = None;
    let mut pos_idx = 0usize;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spa" => spa = true,
            "--name" | "-n" => {
                i += 1;
                name = args.get(i).cloned();
            }
            "--host" => {
                i += 1;
                if let Some(h) = args.get(i) {
                    host = h.clone();
                }
            }
            "--port" | "-p" => {
                i += 1;
                if let Some(p) = args.get(i) {
                    port = p.parse().map_err(|_| "Invalid port")?;
                }
            }
            "--basic-auth-username" => {
                i += 1;
                auth_user = args.get(i).cloned();
            }
            "--basic-auth-password" => {
                i += 1;
                auth_pass = args.get(i).cloned();
            }
            other if !other.starts_with('-') => {
                if pos_idx == 0 {
                    if let Ok(p) = other.parse::<u16>() {
                        port = p;
                    } else {
                        dir = PathBuf::from(other);
                    }
                } else if pos_idx == 1 {
                    port = other.parse().map_err(|_| "Invalid port number")?;
                }
                pos_idx += 1;
            }
            _ => {}
        }
        i += 1;
    }

    let abs_dir = fs::canonicalize(&dir)
        .map_err(|e| format!("Serve path '{}' does not exist: {e}", dir.display()))?;
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let mut worker_args = vec![
        "__serve-worker".to_string(),
        abs_dir.to_string_lossy().into_owned(),
        host,
        port.to_string(),
        if spa { "1".into() } else { "0".into() },
    ];
    if let (Some(u), Some(pw)) = (auth_user, auth_pass) {
        worker_args.push(base64_encode(format!("{u}:{pw}").as_bytes()));
    }

    let spec = AppSpec {
        name: name.unwrap_or_else(|| format!("pm3-http-{port}")),
        script: exe.to_string_lossy().into_owned(),
        interpreter: "none".to_string(),
        args: worker_args,
        cwd: abs_dir,
        ..AppSpec::default()
    };

    handle_table_response(rpc_call(
        paths,
        &RpcRequest::Start {
            specs: vec![spec],
            force: true,
            update_env: false,
            env_profile: None,
        },
        true,
    )?)
}

fn run_serve_worker(args: &[String]) -> Result<(), String> {
    if args.len() < 4 {
        return Err("Invalid __serve-worker args".into());
    }
    let cfg = ServeConfig {
        root_dir: PathBuf::from(&args[0]),
        host: args[1].clone(),
        port: args[2].parse().map_err(|_| "Invalid port")?,
        spa: args[3] == "1",
        basic_auth_b64: args.get(4).cloned(),
    };
    run_static_server(cfg)
}

fn handle_table_response(resp: RpcResponse) -> Result<(), String> {
    match resp {
        RpcResponse::Ok { procs, .. } => {
            print_proc_table(&procs);
            Ok(())
        }
        RpcResponse::Error { message } => Err(message),
    }
}

fn find_flag_value(args: &[String], names: &[&str]) -> Option<String> {
    for i in 0..args.len() {
        if names.contains(&args[i].as_str()) {
            return args.get(i + 1).cloned();
        }
    }
    None
}

fn print_help() {
    println!(
        r#"PM3 v{} — Ultra-Fast, Zero-Bloat, 100% PM2-Compatible Process Manager in Rust

USAGE:
  pm3 <command> [options]

PROCESS LIFECYCLE:
  pm3 start <script|ecosystem|id|name>   Start and daemonize an app or ecosystem config
    -n, --name <name>                    Set process name
    -i, --instances <N|max>              Launch N instances (or 'max' CPU cores)
    --watch [path]                       Watch folder/files via zero-CPU kernel inotify
    --ignore-watch <patterns>            Paths/globs to ignore when watching
    --max-memory-restart <200M|1G>       Auto-restart if RSS exceeds threshold
    -c, --cron <expr>                    5-field cron expression for scheduled restarts
    --env <profile>                      Load env_<profile> from ecosystem file
    --env-file <.env>                    Load environment variables from .env file
    --interpreter <bin|none>             Interpreter override (node, python3, bash, none)
    --node-args / --interpreter-args     Flags passed to interpreter
    --time / --log-date-format <fmt>     Prefix log lines with local ISO timestamps
    --log-type json                      Write structured JSON log lines
    -o <out.log> -e <err.log> -l <all>   Custom log output paths
    --restart-delay <ms|5s>              Delay between crash restarts
    --exp-backoff-restart-delay <100ms>  Exponential backoff crash recovery
    --no-autorestart                     Do not restart process after exit
    -f, --force                          Force launch new instance even if name exists
    --attach                             Stream logs right after starting
  pm3 stop <id|name|namespace|all>       Stop process(es) gracefully
  pm3 restart <id|name|namespace|all>    Restart process(es) (--update-env)
  pm3 reload <id|name|namespace|all>     Rolling sequential reload across instances
  pm3 delete <id|name|namespace|all>     Stop and remove process(es) from list
  pm3 scale <name> <N|+N|-N|max>         Scale running app instances dynamically
  pm3 reset <id|name|all>                Reset restart counters
  pm3 sendSignal <SIGUSR2> <id|name>     Send POSIX signal to process

MONITORING & INSPECTION:
  pm3 list | ls | status                 Display PM2-style process table
  pm3 jlist | prettylist                 Output PM2-compatible JSON process list
  pm3 describe | show <id|name>          Inspect detailed process & Git metadata
  pm3 monit | m                          Interactive full-screen realtime TUI dashboard
  pm3 env <id|name>                      Print environment variables of process
  pm3 pid [name] / pm3 id <name>         Print active OS PIDs or PM3 IDs
  pm3 ping / pm3 report                  Health check latency & ~/.pm2 diagnostic report

LOGS, BACKUPS & PM2 MIGRATION:
  pm3 logs [id|name|all] [--lines 50]    Stream & tail logs (--err, --out, --raw, --nostream)
  pm3 flush [id|name]                    Empty log files safely in-place (zero sparse holes)
  pm3 reloadLogs                         Trigger native gzip log rotation check
  pm3 save | dump [--snapshot <name>]    Save process list to ~/.pm2/dump.pm2 (+ .bak)
  pm3 resurrect [file]                   Restore from dump.pm2 (auto-fallback to dump.pm2.bak)
  pm3 cleardump [--all]                  Clear saved dump.pm2
  pm3 backup [create|list|restore]       Create/restore portable .pm3bak.gz full archive
  pm3 takeover [--kill-pm2]              Seamlessly migrate running Node PM2 into PM3

DEPLOYMENT, SERVE & SYSTEM:
  pm3 serve [dir] [port] [--spa]         Built-in static HTTP/1.1 & SPA server (no Node needed!)
  pm3 init [full|simple|json|yaml|toml]  Generate ecosystem configuration file
  pm3 deploy <config> <env> [setup|...]  SSH + Git zero-dependency remote deployment
  pm3 startup [systemd|openrc|launchd]   Install boot service (--user for rootless systemd!)
  pm3 unstartup [--user]                 Remove boot service
  pm3 set / get / conf / unset           Configure ~/.pm2/module_conf.json (pm2-logrotate, etc.)
  pm3 update / pm3 kill                  Hot-reload or shut down PM3 daemon
  pm3 completion [fish|zsh|bash]         Generate shell tab-completion script
"#,
        env!("CARGO_PKG_VERSION")
    );
}
