use crate::model::{
    parse_byte_size, parse_duration_ms, AppSpec, DeployEnvConfig, EcosystemFile, ExecMode,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Checks if a path looks like a PM2/PM3 ecosystem or dump config file rather than an executable script.
pub fn is_ecosystem_path(path: &Path) -> bool {
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if fname == "dump.pm2"
        || fname == "dump.pm2.bak"
        || fname == "package.json"
        || fname == "process.json"
        || fname == "pm2.json"
        || fname == "pm3.json"
        || fname.starts_with("ecosystem.")
        || fname.ends_with(".config.js")
        || fname.ends_with(".config.cjs")
        || fname.ends_with(".config.mjs")
        || fname.ends_with(".config.ts")
        || fname.ends_with(".config.json")
        || fname.ends_with(".pm2.json")
    {
        return true;
    }
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "json" | "json5" | "yaml" | "yml" | "toml"
    )
}

/// Auto-discovers an ecosystem config in `dir` when the user runs `pm3 start` with no target.
pub fn discover_default_ecosystem(dir: &Path) -> Option<PathBuf> {
    const CANDIDATES: &[&str] = &[
        "ecosystem.config.js",
        "ecosystem.config.cjs",
        "ecosystem.config.mjs",
        "ecosystem.config.json",
        "ecosystem.json",
        "ecosystem.yaml",
        "ecosystem.yml",
        "ecosystem.toml",
        "pm3.toml",
        "pm3.json",
        "pm2.json",
        "process.json",
        "process.yml",
    ];
    for c in CANDIDATES {
        let p = dir.join(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Loads any PM2/PM3 ecosystem file (`.js`, `.cjs`, `.mjs`, `.json`, `.json5`, `.yaml`, `.yml`, `.toml`, `package.json`, or `dump.pm2`).
pub fn load_ecosystem_file(path: &Path) -> Result<EcosystemFile, String> {
    let abs_path = fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        }
    });
    let base_dir = abs_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let raw = fs::read_to_string(&abs_path)
        .map_err(|e| format!("Failed to read {}: {e}", abs_path.display()))?;

    let fname = abs_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = abs_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let val: Value = if fname == "package.json" {
        let pkg: Value = serde_json::from_str(&raw)
            .or_else(|_| parse_js_or_json5(&raw, &base_dir))
            .map_err(|e| format!("Invalid package.json: {e}"))?;
        extract_from_package_json(&pkg, &base_dir)?
    } else if ext == "yaml" || ext == "yml" {
        parse_yaml_to_json(&raw)?
    } else if ext == "toml" {
        parse_toml_to_json(&raw)?
    } else if ext == "js" || ext == "cjs" || ext == "mjs" || ext == "ts" {
        match parse_js_or_json5(&raw, &base_dir) {
            Ok(v) => v,
            Err(native_err) => eval_js_with_node_fallback(&abs_path).map_err(|node_err| {
                format!(
                    "Could not parse {} natively ({native_err}) or via node ({node_err})",
                    abs_path.display()
                )
            })?,
        }
    } else {
        serde_json::from_str(&raw)
            .or_else(|_| parse_js_or_json5(&raw, &base_dir))
            .map_err(|e| format!("Invalid JSON/config in {}: {e}", abs_path.display()))?
    };

    value_to_ecosystem(&val, &base_dir)
}

fn extract_from_package_json(pkg: &Value, base_dir: &Path) -> Result<Value, String> {
    let obj = pkg
        .as_object()
        .ok_or_else(|| "package.json root must be an object".to_string())?;
    if let Some(pm3_cfg) = obj.get("pm3").or_else(|| obj.get("pm2")) {
        return Ok(pm3_cfg.clone());
    }
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            base_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("app")
        });
    if let Some(main_script) = obj.get("main").and_then(Value::as_str) {
        return Ok(serde_json::json!({
            "apps": [{ "name": name, "script": main_script }]
        }));
    }
    if let Some(start_cmd) = obj
        .get("scripts")
        .and_then(Value::as_object)
        .and_then(|s| s.get("start"))
        .and_then(Value::as_str)
    {
        return Ok(serde_json::json!({
            "apps": [{
                "name": name,
                "script": "/bin/sh",
                "interpreter": "none",
                "args": ["-c", start_cmd]
            }]
        }));
    }
    Err("package.json has neither pm2/pm3 block, main field, nor scripts.start".to_string())
}

fn eval_js_with_node_fallback(path: &Path) -> Result<Value, String> {
    let snippet = "const p = process.argv[1]; const m = require(p); console.log(JSON.stringify(m && m.default ? m.default : m));";
    let out = Command::new("node")
        .arg("-e")
        .arg(snippet)
        .arg(path)
        .output()
        .map_err(|e| format!("node not available: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid JSON from node: {e}"))
}

/// Converts any PM2 JSON representation (Ecosystem `{ apps, deploy }`, single app object, `apps` array, or `dump.pm2` array) into `EcosystemFile`.
pub fn value_to_ecosystem(val: &Value, base_dir: &Path) -> Result<EcosystemFile, String> {
    let mut eco = EcosystemFile::default();
    match val {
        Value::Array(arr) => {
            for item in arr {
                eco.apps.push(parse_app_value(item, base_dir)?);
            }
        }
        Value::Object(obj) => {
            if let Some(apps_val) = obj.get("apps") {
                match apps_val {
                    Value::Array(arr) => {
                        for item in arr {
                            eco.apps.push(parse_app_value(item, base_dir)?);
                        }
                    }
                    Value::Object(_) => {
                        eco.apps.push(parse_app_value(apps_val, base_dir)?);
                    }
                    _ => return Err("'apps' field must be an array or object".to_string()),
                }
            } else if obj.contains_key("script")
                || obj.contains_key("pm_exec_path")
                || obj.contains_key("pm2_env")
            {
                eco.apps.push(parse_app_value(val, base_dir)?);
            }
            if let Some(Value::Object(deploy_map)) = obj.get("deploy") {
                for (env_name, dval) in deploy_map {
                    if let Some(dobj) = dval.as_object() {
                        eco.deploy.insert(env_name.clone(), parse_deploy_obj(dobj));
                    }
                }
            }
        }
        _ => return Err("Config root must be an object or array".to_string()),
    }
    Ok(eco)
}

fn parse_deploy_obj(obj: &Map<String, Value>) -> DeployEnvConfig {
    let str_field = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let opt_str = |k1: &str, k2: &str| {
        obj.get(k1)
            .or_else(|| obj.get(k2))
            .and_then(Value::as_str)
            .map(String::from)
    };
    let hosts = match obj.get("host") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| {
                if let Some(s) = v.as_str() {
                    Some(s.to_string())
                } else if let Some(o) = v.as_object() {
                    o.get("host").and_then(Value::as_str).map(String::from)
                } else {
                    None
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    let ssh_options = match obj.get("ssh_options") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    };
    let mut env_map = BTreeMap::new();
    if let Some(Value::Object(em)) = obj.get("env") {
        for (k, v) in em {
            if let Some(s) = value_to_env_string(v) {
                env_map.insert(k.clone(), s);
            }
        }
    }
    DeployEnvConfig {
        user: str_field("user"),
        hosts,
        port: obj
            .get("port")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .map(|p| p as u16),
        git_ref: obj
            .get("ref")
            .and_then(Value::as_str)
            .unwrap_or("origin/main")
            .to_string(),
        repo: str_field("repo"),
        path: str_field("path"),
        ssh_options,
        key: opt_str("key", "ssh_key"),
        pre_setup: opt_str("pre-setup", "pre_setup"),
        post_setup: opt_str("post-setup", "post_setup"),
        pre_deploy_local: opt_str("pre-deploy-local", "pre_deploy_local"),
        pre_deploy: opt_str("pre-deploy", "pre_deploy"),
        post_deploy: opt_str("post-deploy", "post_deploy"),
        env: env_map,
    }
}

/// Parses a single PM2 app object from either an Ecosystem file, `dump.pm2` entry, or `pm2 jlist` entry.
pub fn parse_app_value(val: &Value, base_dir: &Path) -> Result<AppSpec, String> {
    let raw_obj = val
        .as_object()
        .ok_or_else(|| "App entry must be a JSON object".to_string())?;

    // Unwrap `{ pm2_env: { ... } }` if importing from `pm2 jlist` output
    let obj = if let Some(Value::Object(inner)) = raw_obj.get("pm2_env") {
        inner
    } else {
        raw_obj
    };

    let is_dump_entry = obj.contains_key("pm_exec_path") || obj.contains_key("pm_out_log_path");

    let mut spec = AppSpec::default();

    // Working directory first so relative paths resolve against cwd
    let cwd_path = obj
        .get("cwd")
        .or_else(|| obj.get("pm_cwd"))
        .and_then(Value::as_str)
        .map(|s| resolve_against(base_dir, s))
        .unwrap_or_else(|| base_dir.to_path_buf());
    spec.cwd = cwd_path.clone();

    // Script / executable
    let script_raw = obj
        .get("script")
        .or_else(|| obj.get("pm_exec_path"))
        .and_then(Value::as_str)
        .ok_or_else(|| "App entry is missing 'script' or 'pm_exec_path'".to_string())?;
    spec.script = script_raw.to_string();

    // Name (defaults to script file stem just like PM2)
    spec.name = obj
        .get("name")
        .or_else(|| raw_obj.get("name"))
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| {
            Path::new(script_raw)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("app")
                .to_string()
        });

    if let Some(ns) = obj.get("namespace").and_then(Value::as_str) {
        if !ns.trim().is_empty() {
            spec.namespace = ns.to_string();
        }
    }

    // Args & interpreter args
    if let Some(a) = obj.get("args") {
        spec.args = parse_string_or_list(a);
    }
    if let Some(na) = obj
        .get("interpreter_args")
        .or_else(|| obj.get("node_args"))
    {
        spec.interpreter_args = parse_string_or_list(na);
    }

    if let Some(interp) = obj
        .get("interpreter")
        .or_else(|| obj.get("exec_interpreter"))
        .and_then(Value::as_str)
    {
        spec.interpreter = interp.to_string();
    }

    if let Some(mode) = obj.get("exec_mode").and_then(Value::as_str) {
        spec.exec_mode = ExecMode::parse(mode);
    }

    if let Some(inst) = obj.get("instances") {
        spec.instances = match inst {
            Value::Number(n) => n.as_i64().unwrap_or(1) as i32,
            Value::String(s) => {
                if s.eq_ignore_ascii_case("max") || s == "0" {
                    0
                } else {
                    s.parse::<i32>().unwrap_or(1)
                }
            }
            _ => 1,
        };
        if spec.instances != 1 && obj.get("exec_mode").is_none() {
            // PM2 defaults to cluster semantics when instances > 1 or "max"
            spec.exec_mode = ExecMode::Cluster;
        }
    }

    // Load env_file (.env) if specified in ecosystem
    if let Some(env_file_val) = obj.get("env_file") {
        for ef in parse_string_or_list(env_file_val) {
            let ef_path = resolve_against(&spec.cwd, &ef);
            if let Ok(dotenv_vars) = load_dotenv_file(&ef_path) {
                for (k, v) in dotenv_vars {
                    spec.env.insert(k, v);
                }
            }
        }
    }

    // In dump.pm2, top-level UPPERCASE environment variables are stored directly on the entry object
    if is_dump_entry {
        for (k, v) in obj {
            if is_known_pm2_meta_key(k) {
                if !is_core_mapped_pm2_key(k) {
                    spec.extra_pm2_fields.insert(k.clone(), v.clone());
                }
                continue;
            }
            if let Some(sv) = value_to_env_string(v) {
                spec.env.insert(k.clone(), sv);
            } else {
                spec.extra_pm2_fields.insert(k.clone(), v.clone());
            }
        }
    }

    // Explicit `env` map overrides inherited dump env
    if let Some(Value::Object(em)) = obj.get("env") {
        for (k, v) in em {
            if let Some(sv) = value_to_env_string(v) {
                spec.env.insert(k.clone(), sv);
            }
        }
    }

    // `env_<profile>` blocks (`env_production`, `env_staging`, etc.)
    for (k, v) in obj {
        if let Some(profile_name) = k.strip_prefix("env_") {
            if profile_name != "file" {
                if let Some( em) = v.as_object() {
                    let mut pmap = BTreeMap::new();
                    for (ek, ev) in em {
                        if let Some(sv) = value_to_env_string(ev) {
                            pmap.insert(ek.clone(), sv);
                        }
                    }
                    spec.env_profiles.insert(profile_name.to_string(), pmap);
                }
            }
        }
    }

    if let Some(fe) = obj.get("filter_env") {
        spec.filter_env = parse_string_or_list(fe);
    }

    // Logs & PID paths
    if let Some(p) = obj
        .get("out_file")
        .or_else(|| obj.get("output"))
        .or_else(|| obj.get("pm_out_log_path"))
        .and_then(Value::as_str)
    {
        if p == "/dev/null" || p.eq_ignore_ascii_case("NULL") {
            spec.out_log_path = Some(PathBuf::from("/dev/null"));
        } else {
            spec.out_log_path = Some(resolve_against(&spec.cwd, p));
        }
    }
    if let Some(p) = obj
        .get("error_file")
        .or_else(|| obj.get("error"))
        .or_else(|| obj.get("pm_err_log_path"))
        .and_then(Value::as_str)
    {
        if p == "/dev/null" || p.eq_ignore_ascii_case("NULL") {
            spec.err_log_path = Some(PathBuf::from("/dev/null"));
        } else {
            spec.err_log_path = Some(resolve_against(&spec.cwd, p));
        }
    }
    if let Some(p) = obj
        .get("log_file")
        .or_else(|| obj.get("log"))
        .or_else(|| obj.get("combined"))
        .and_then(Value::as_str)
    {
        spec.combined_log_path = Some(resolve_against(&spec.cwd, p));
    }
    if let Some(p) = obj
        .get("pid_file")
        .or_else(|| obj.get("pid"))
        .or_else(|| obj.get("pm_pid_path"))
        .and_then(Value::as_str)
    {
        spec.pid_path = Some(resolve_against(&spec.cwd, p));
    }
    if let Some(m) = obj
        .get("merge_logs")
        .or_else(|| obj.get("combine_logs"))
        .and_then(Value::as_bool)
    {
        spec.merge_logs = m;
    }
    if let Some(t) = obj.get("time").and_then(Value::as_bool) {
        if t {
            spec.log_date_format = Some("YYYY-MM-DD HH:mm:ss Z".to_string());
        }
    }
    if let Some(fmt) = obj.get("log_date_format").and_then(Value::as_str) {
        if !fmt.is_empty() {
            spec.log_date_format = Some(fmt.to_string());
        }
    }
    if let Some(lt) = obj.get("log_type").and_then(Value::as_str) {
        spec.log_type_json = lt.eq_ignore_ascii_case("json");
    }
    if let Some(dl) = obj.get("disable_logs").and_then(Value::as_bool) {
        spec.disable_logs = dl;
    }

    // Restart, memory, cron, watch & signal policies
    if let Some(ar) = obj.get("autorestart").and_then(Value::as_bool) {
        spec.autorestart = ar;
    }
    if let Some(as_) = obj.get("autostart").and_then(Value::as_bool) {
        spec.autostart = as_;
    }
    if let Some(mr) = obj.get("max_restarts").and_then(Value::as_u64) {
        spec.max_restarts = mr as u32;
    }
    if let Some(mu) = obj.get("min_uptime") {
        if let Some(ms) = value_to_duration_ms(mu) {
            spec.min_uptime_ms = ms;
        }
    }
    if let Some(rd) = obj.get("restart_delay") {
        if let Some(ms) = value_to_duration_ms(rd) {
            spec.restart_delay_ms = ms;
        }
    }
    if let Some(eb) = obj.get("exp_backoff_restart_delay") {
        if let Some(ms) = value_to_duration_ms(eb) {
            spec.exp_backoff_restart_delay_ms = ms;
        }
    }
    if let Some(mm) = obj.get("max_memory_restart") {
        spec.max_memory_restart = match mm {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => parse_byte_size(s),
            _ => None,
        };
    }
    if let Some(cr) = obj
        .get("cron_restart")
        .or_else(|| obj.get("cron"))
        .and_then(Value::as_str)
    {
        if !cr.trim().is_empty() {
            spec.cron_restart = Some(cr.trim().to_string());
        }
    }

    if let Some(w) = obj.get("watch") {
        match w {
            Value::Bool(true) => spec.watch = vec![spec.cwd.clone()],
            Value::Bool(false) => spec.watch.clear(),
            Value::String(s) => spec.watch = vec![resolve_against(&spec.cwd, s)],
            Value::Array(arr) => {
                spec.watch = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| resolve_against(&spec.cwd, s))
                    .collect();
            }
            _ => {}
        }
    }
    if let Some(iw) = obj.get("ignore_watch") {
        let parsed = parse_string_or_list(iw);
        if !parsed.is_empty() {
            spec.ignore_watch = parsed;
        }
    }
    if let Some(wd) = obj.get("watch_delay") {
        if let Some(ms) = value_to_duration_ms(wd) {
            spec.watch_delay_ms = ms;
        }
    }
    if let Some(kt) = obj.get("kill_timeout") {
        if let Some(ms) = value_to_duration_ms(kt) {
            spec.kill_timeout_ms = ms;
        }
    }
    if let Some(ks) = obj.get("kill_signal").and_then(Value::as_str) {
        spec.kill_signal = ks.to_string();
    }
    if let Some(lt) = obj.get("listen_timeout") {
        if let Some(ms) = value_to_duration_ms(lt) {
            spec.listen_timeout_ms = ms;
        }
    }
    if let Some(wr) = obj.get("wait_ready").and_then(Value::as_bool) {
        spec.wait_ready = wr;
    }
    if let Some(tk) = obj.get("treekill").and_then(Value::as_bool) {
        spec.treekill = tk;
    }
    if let Some(iv) = obj.get("instance_var").and_then(Value::as_str) {
        spec.instance_var = iv.to_string();
    }
    if let Some(inc) = obj.get("increment_var").and_then(Value::as_str) {
        spec.increment_var = Some(inc.to_string());
    }
    if let Some(u) = obj.get("uid").and_then(Value::as_u64) {
        spec.uid = Some(u as u32);
    }
    if let Some(g) = obj.get("gid").and_then(Value::as_u64) {
        spec.gid = Some(g as u32);
    }
    if let Some(un) = obj.get("username").or_else(|| obj.get("user")).and_then(Value::as_str) {
        spec.username = Some(un.to_string());
    }
    if let Some(ver) = obj.get("version").and_then(Value::as_str) {
        spec.version = Some(ver.to_string());
    }
    if let Some(pre) = obj.get("pre_stop").and_then(Value::as_str) {
        spec.pre_stop_hook = Some(pre.to_string());
    }
    if let Some(post) = obj.get("post_start").and_then(Value::as_str) {
        spec.post_start_hook = Some(post.to_string());
    }

    // Historical dump restoration state
    if is_dump_entry {
        spec.restored_restart_time = obj
            .get("restart_time")
            .and_then(Value::as_u64)
            .map(|n| n as u32);
        spec.restored_created_at = obj.get("created_at").and_then(Value::as_u64);
        spec.restored_unique_id = obj
            .get("unique_id")
            .and_then(Value::as_str)
            .map(String::from);
        spec.restored_status = obj.get("status").and_then(Value::as_str).map(String::from);
    }

    Ok(spec)
}

fn is_known_pm2_meta_key(k: &str) -> bool {
    is_core_mapped_pm2_key(k)
        || matches!(
            k,
            "_tree_pids"
                | "automation"
                | "axm_actions"
                | "axm_dynamic"
                | "axm_monitor"
                | "axm_options"
                | "kill_retry_time"
                | "km_link"
                | "pmx"
                | "vizion"
                | "vizion_running"
                | "windowsHide"
                | "unstable_restarts"
                | "pm_uptime"
                | "exit_code"
                | "prev_restart_delay"
                | "source_map_support"
        )
}

fn is_core_mapped_pm2_key(k: &str) -> bool {
    matches!(
        k,
        "name"
            | "namespace"
            | "script"
            | "pm_exec_path"
            | "cwd"
            | "pm_cwd"
            | "args"
            | "node_args"
            | "interpreter_args"
            | "interpreter"
            | "exec_interpreter"
            | "exec_mode"
            | "instances"
            | "env"
            | "filter_env"
            | "out_file"
            | "output"
            | "pm_out_log_path"
            | "error_file"
            | "error"
            | "pm_err_log_path"
            | "log_file"
            | "pid_file"
            | "pid"
            | "pm_pid_path"
            | "merge_logs"
            | "combine_logs"
            | "log_date_format"
            | "log_type"
            | "disable_logs"
            | "autorestart"
            | "autostart"
            | "max_restarts"
            | "min_uptime"
            | "restart_delay"
            | "exp_backoff_restart_delay"
            | "max_memory_restart"
            | "cron_restart"
            | "cron"
            | "watch"
            | "ignore_watch"
            | "watch_delay"
            | "kill_timeout"
            | "kill_signal"
            | "listen_timeout"
            | "wait_ready"
            | "treekill"
            | "instance_var"
            | "increment_var"
            | "uid"
            | "gid"
            | "username"
            | "version"
            | "created_at"
            | "restart_time"
            | "unique_id"
            | "status"
            | "pm_id"
    )
}

fn resolve_against(base: &Path, raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn value_to_env_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn value_to_duration_ms(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => parse_duration_ms(s),
        _ => None,
    }
}

fn parse_string_or_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(arr) => arr
            .iter()
            .filter_map(value_to_env_string)
            .collect(),
        Value::String(s) => shell_split(s),
        _ => Vec::new(),
    }
}

/// Splits a shell-style argument string respecting single and double quotes.
pub fn shell_split(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut chars = input.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;

    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur.push(c);
            }
        } else if in_double {
            if c == '"' {
                in_double = false;
            } else if c == '\\' {
                if let Some(nc) = chars.next() {
                    cur.push(nc);
                }
            } else {
                cur.push(c);
            }
        } else {
            match c {
                '\'' => in_single = true,
                '"' => in_double = true,
                '\\' => {
                    if let Some(nc) = chars.next() {
                        cur.push(nc);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        args.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            }
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

/// Loads a `.env` file into key-value pairs without external crates.
pub fn load_dotenv_file(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed reading env file {}: {e}", path.display()))?;
    Ok(parse_dotenv(&raw))
}

pub fn parse_dotenv(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let stripped = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        let Some((k, v)) = stripped.split_once('=') else {
            continue;
        };
        let key = k.trim().to_string();
        if key.is_empty() {
            continue;
        }
        let mut val = v.trim().to_string();
        if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            let quote = val.chars().next().unwrap();
            val = val[1..val.len() - 1].to_string();
            if quote == '"' {
                val = val.replace("\\n", "\n").replace("\\\"", "\"");
            }
        } else if let Some(comment_idx) = val.find(" #") {
            val.truncate(comment_idx);
            val = val.trim().to_string();
        }
        out.insert(key, val);
    }
    out
}

// ============================================================================
// Native Zero-Node JS Object / JSON5 Parser (`ecosystem.config.js` / `.json5`)
// ============================================================================

pub fn parse_js_or_json5(input: &str, base_dir: &Path) -> Result<Value, String> {
    let mut parser = JsObjParser {
        bytes: input.as_bytes(),
        pos: 0,
        base_dir,
    };
    parser.skip_js_preamble();
    let v = parser.parse_expr()?;
    Ok(v)
}

struct JsObjParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    base_dir: &'a Path,
}

impl<'a> JsObjParser<'a> {
    fn skip_ws_and_comments(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() || b == 0xEF || b == 0xBB || b == 0xBF {
                self.pos += 1;
            } else if b == b'/' && self.pos + 1 < self.bytes.len() {
                if self.bytes[self.pos + 1] == b'/' {
                    self.pos += 2;
                    while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                        self.pos += 1;
                    }
                } else if self.bytes[self.pos + 1] == b'*' {
                    self.pos += 2;
                    while self.pos + 1 < self.bytes.len() {
                        if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                            self.pos += 2;
                            break;
                        }
                        self.pos += 1;
                    }
                } else {
                    break;
                }
            } else {
                break;
            }
        }
    }

    /// Skips common CommonJS/ESM boilerplate before the exported object/array:
    /// `const path = require('path'); module.exports = { ... }` or `export default { ... }`.
    fn skip_js_preamble(&mut self) {
        loop {
            self.skip_ws_and_comments();
            if self.pos >= self.bytes.len() {
                break;
            }
            let ch = self.bytes[self.pos];
            if ch == b'{' || ch == b'[' {
                break;
            }
            let rem = &self.bytes[self.pos..];
            if rem.starts_with(b"module.exports") {
                self.pos += b"module.exports".len();
                self.skip_ws_and_comments();
                if self.eat_byte(b'=') {
                    self.skip_ws_and_comments();
                    break;
                }
            } else if rem.starts_with(b"export") {
                self.pos += b"export".len();
                self.skip_ws_and_comments();
                if self.bytes[self.pos..].starts_with(b"default") {
                    self.pos += b"default".len();
                    self.skip_ws_and_comments();
                    break;
                }
            } else {
                // Skip top-level statement up to `;` or `\n` (e.g. `'use strict';` or `const path = require('path');`)
                while self.pos < self.bytes.len()
                    && self.bytes[self.pos] != b';'
                    && self.bytes[self.pos] != b'\n'
                {
                    self.pos += 1;
                }
                if self.pos < self.bytes.len() {
                    self.pos += 1;
                }
            }
        }
    }

    fn eat_byte(&mut self, expected: u8) -> bool {
        self.skip_ws_and_comments();
        if self.pos < self.bytes.len() && self.bytes[self.pos] == expected {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_expr(&mut self) -> Result<Value, String> {
        let mut left = self.parse_primary()?;
        loop {
            self.skip_ws_and_comments();
            if self.pos + 1 < self.bytes.len() {
                let two = &self.bytes[self.pos..self.pos + 2];
                if two == b"||" || two == b"??" {
                    let is_nullish = two == b"??";
                    self.pos += 2;
                    let right = self.parse_primary()?;
                    let use_right = if is_nullish {
                        left.is_null()
                    } else {
                        match &left {
                            Value::Null => true,
                            Value::Bool(false) => true,
                            Value::String(s) => s.is_empty(),
                            Value::Number(n) => n.as_i64() == Some(0),
                            _ => false,
                        }
                    };
                    if use_right {
                        left = right;
                    }
                    continue;
                }
            }
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'+' {
                self.pos += 1;
                let right = self.parse_primary()?;
                if let (Some(ls), Some(rs)) = (value_to_env_string(&left), value_to_env_string(&right)) {
                    left = Value::String(format!("{ls}{rs}"));
                    continue;
                }
            }
            break;
        }
        Ok(left)
    }

    fn parse_primary(&mut self) -> Result<Value, String> {
        self.skip_ws_and_comments();
        if self.pos >= self.bytes.len() {
            return Err("Unexpected EOF".to_string());
        }
        match self.bytes[self.pos] {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' | b'\'' => self.parse_quoted_string().map(Value::String),
            b'`' => self.parse_template_string().map(Value::String),
            b'(' => {
                self.pos += 1;
                let v = self.parse_expr()?;
                if !self.eat_byte(b')') {
                    return Err("Expected ')'".to_string());
                }
                Ok(v)
            }
            b'-' | b'+' | b'0'..=b'9' => self.parse_number(),
            _ => self.parse_ident_or_expr(),
        }
    }

    fn parse_object(&mut self) -> Result<Value, String> {
        self.pos += 1; // '{'
        let mut map = Map::new();
        loop {
            self.skip_ws_and_comments();
            if self.pos >= self.bytes.len() {
                return Err("Unterminated object".to_string());
            }
            if self.bytes[self.pos] == b'}' {
                self.pos += 1;
                break;
            }
            let key = match self.bytes[self.pos] {
                b'"' | b'\'' => self.parse_quoted_string()?,
                b'[' => {
                    self.pos += 1;
                    let kexpr = self.parse_expr()?;
                    if !self.eat_byte(b']') {
                        return Err("Expected ']' in computed key".to_string());
                    }
                    value_to_env_string(&kexpr).unwrap_or_default()
                }
                _ => self.parse_ident()?,
            };
            if !self.eat_byte(b':') {
                return Err(format!("Expected ':' after key '{key}'"));
            }
            let val = self.parse_expr()?;
            map.insert(key, val);
            self.skip_ws_and_comments();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b',' {
                self.pos += 1;
            }
        }
        Ok(Value::Object(map))
    }

    fn parse_array(&mut self) -> Result<Value, String> {
        self.pos += 1; // '['
        let mut arr = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.pos >= self.bytes.len() {
                return Err("Unterminated array".to_string());
            }
            if self.bytes[self.pos] == b']' {
                self.pos += 1;
                break;
            }
            arr.push(self.parse_expr()?);
            self.skip_ws_and_comments();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b',' {
                self.pos += 1;
            }
        }
        Ok(Value::Array(arr))
    }

    fn parse_quoted_string(&mut self) -> Result<String, String> {
        let quote = self.bytes[self.pos];
        self.pos += 1;
        let mut out = Vec::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == quote {
                return String::from_utf8(out).map_err(|e| e.to_string());
            }
            if b == b'\\' && self.pos < self.bytes.len() {
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'\\' => out.push(b'\\'),
                    b'\'' => out.push(b'\''),
                    b'"' => out.push(b'"'),
                    b'0' => out.push(0),
                    other => out.push(other),
                }
            } else {
                out.push(b);
            }
        }
        Err("Unterminated string literal".to_string())
    }

    fn parse_template_string(&mut self) -> Result<String, String> {
        self.pos += 1; // '`'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'`' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'$' && self.pos + 1 < self.bytes.len() && self.bytes[self.pos + 1] == b'{' {
                self.pos += 2;
                let inner = self.parse_expr()?;
                if !self.eat_byte(b'}') {
                    return Err("Expected '}' in template string".to_string());
                }
                if let Some(s) = value_to_env_string(&inner) {
                    out.push_str(&s);
                }
            } else {
                let s = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|e| e.to_string())?;
                let ch = s.chars().next().unwrap();
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("Unterminated template literal".to_string())
    }

    fn parse_number(&mut self) -> Result<Value, String> {
        let start = self.pos;
        if self.bytes[self.pos] == b'-' || self.bytes[self.pos] == b'+' {
            self.pos += 1;
        }
        if self.pos + 1 < self.bytes.len()
            && self.bytes[self.pos] == b'0'
            && (self.bytes[self.pos + 1] == b'x' || self.bytes[self.pos + 1] == b'X')
        {
            self.pos += 2;
            let hex_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_hexdigit() {
                self.pos += 1;
            }
            let hex_str = std::str::from_utf8(&self.bytes[hex_start..self.pos]).unwrap_or("0");
            let val = i64::from_str_radix(hex_str, 16).map_err(|e| e.to_string())?;
            return Ok(Value::Number(val.into()));
        }
        let mut is_float = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() || b == b'_' {
                self.pos += 1;
            } else if b == b'.' || b == b'e' || b == b'E' {
                is_float = true;
                self.pos += 1;
                if self.pos < self.bytes.len()
                    && (self.bytes[self.pos] == b'+' || self.bytes[self.pos] == b'-')
                {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .unwrap_or("0")
            .replace('_', "");
        let clean = raw.strip_prefix('+').unwrap_or(&raw);
        if is_float {
            let f: f64 = clean.parse().map_err(|e: std::num::ParseFloatError| e.to_string())?;
            serde_json::Number::from_f64(f)
                .map(Value::Number)
                .ok_or_else(|| "Non-finite number".to_string())
        } else {
            let i: i64 = clean.parse().map_err(|e: std::num::ParseIntError| e.to_string())?;
            Ok(Value::Number(i.into()))
        }
    }

    fn parse_ident(&mut self) -> Result<String, String> {
        self.skip_ws_and_comments();
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b == b'-' || b == b'.' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(format!("Unexpected token at byte {}", self.pos));
        }
        Ok(std::str::from_utf8(&self.bytes[start..self.pos])
            .unwrap_or("")
            .to_string())
    }

    fn parse_ident_or_expr(&mut self) -> Result<Value, String> {
        let ident = self.parse_ident()?;
        match ident.as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "null" | "undefined" => Ok(Value::Null),
            "__dirname" => Ok(Value::String(self.base_dir.to_string_lossy().into_owned())),
            "path.join" | "path.resolve" => {
                if !self.eat_byte(b'(') {
                    return Err("Expected '(' after path.join".to_string());
                }
                let mut joined = PathBuf::new();
                loop {
                    self.skip_ws_and_comments();
                    if self.eat_byte(b')') {
                        break;
                    }
                    let part = self.parse_expr()?;
                    if let Some(s) = value_to_env_string(&part) {
                        if joined.as_os_str().is_empty() {
                            joined = PathBuf::from(s);
                        } else {
                            joined = joined.join(s.trim_start_matches('/'));
                        }
                    }
                    let _ = self.eat_byte(b',');
                }
                Ok(Value::String(joined.to_string_lossy().into_owned()))
            }
            "os.cpus" => {
                // Handle `os.cpus().length`
                if self.eat_byte(b'(') {
                    let _ = self.eat_byte(b')');
                    if self.eat_byte(b'.') {
                        let _ = self.parse_ident();
                    }
                }
                let cpus = std::thread::available_parallelism()
                    .map(|n| n.get() as i64)
                    .unwrap_or(1);
                Ok(Value::Number(cpus.into()))
            }
            "Number" | "parseInt" => {
                if !self.eat_byte(b'(') {
                    return Err("Expected '('".to_string());
                }
                let inner = self.parse_expr()?;
                while self.eat_byte(b',') {
                    let _ = self.parse_expr()?;
                }
                if !self.eat_byte(b')') {
                    return Err("Expected ')'".to_string());
                }
                if let Some(s) = value_to_env_string(&inner) {
                    if let Ok(n) = s.trim().parse::<i64>() {
                        return Ok(Value::Number(n.into()));
                    }
                }
                Ok(Value::Null)
            }
            s if s.starts_with("process.env.") => {
                let var = &s["process.env.".len()..];
                Ok(env::var(var).map(Value::String).unwrap_or(Value::Null))
            }
            "process.env" => {
                if self.eat_byte(b'[') {
                    let key_val = self.parse_expr()?;
                    if !self.eat_byte(b']') {
                        return Err("Expected ']'".to_string());
                    }
                    if let Some(k) = value_to_env_string(&key_val) {
                        return Ok(env::var(k).map(Value::String).unwrap_or(Value::Null));
                    }
                }
                Ok(Value::Null)
            }
            _ => Err(format!("Unsupported dynamic JS expression '{ident}'")),
        }
    }
}

// ============================================================================
// Lightweight Native YAML Parser (Ecosystem `.yml` / `.yaml`)
// ============================================================================

pub fn parse_yaml_to_json(raw: &str) -> Result<Value, String> {
    let mut lines: Vec<(usize, &str)> = Vec::new();
    for line in raw.lines() {
        let cleaned = strip_yaml_comment(line);
        let trimmed_end = cleaned.trim_end();
        let trimmed = trimmed_end.trim_start();
        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
            continue;
        }
        let indent = trimmed_end.len() - trimmed.len();
        lines.push((indent, trimmed));
    }
    if lines.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let mut idx = 0;
    parse_yaml_node(&lines, &mut idx, lines[0].0)
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_s = false;
    let mut in_d = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' if !in_d => in_s = !in_s,
            b'"' if !in_s => in_d = !in_d,
            b'#' if !in_s && !in_d && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                return &line[..i];
            }
            _ => {}
        }
    }
    line
}

fn parse_yaml_node(lines: &[(usize, &str)], idx: &mut usize, min_indent: usize) -> Result<Value, String> {
    if *idx >= lines.len() {
        return Ok(Value::Null);
    }
    let (cur_indent, cur_text) = lines[*idx];
    if cur_indent < min_indent {
        return Ok(Value::Null);
    }
    if cur_text.starts_with("- ") || cur_text == "-" {
        let mut arr = Vec::new();
        while *idx < lines.len() {
            let (ind, txt) = lines[*idx];
            if ind != cur_indent || !(txt.starts_with("- ") || txt == "-") {
                break;
            }
            let after_dash = if txt == "-" { "" } else { txt[2..].trim() };
            *idx += 1;
            if after_dash.is_empty() {
                if *idx < lines.len() && lines[*idx].0 > ind {
                    let child_indent = lines[*idx].0;
                    arr.push(parse_yaml_node(lines, idx, child_indent)?);
                } else {
                    arr.push(Value::Null);
                }
            } else if let Some((k, v)) = split_yaml_kv(after_dash) {
                let mut item_map = Map::new();
                if v.is_empty() {
                    if *idx < lines.len() && lines[*idx].0 > ind {
                        let child_indent = lines[*idx].0;
                        item_map.insert(k, parse_yaml_node(lines, idx, child_indent)?);
                    } else {
                        item_map.insert(k, Value::Null);
                    }
                } else {
                    item_map.insert(k, parse_yaml_scalar(v)?);
                }
                while *idx < lines.len() && lines[*idx].0 > ind {
                    let (sub_ind, sub_txt) = lines[*idx];
                    if sub_txt.starts_with("- ") || sub_txt == "-" {
                        break;
                    }
                    if let Some((sk, sv)) = split_yaml_kv(sub_txt) {
                        *idx += 1;
                        if sv.is_empty() {
                            if *idx < lines.len() && lines[*idx].0 > sub_ind {
                                let ci = lines[*idx].0;
                                item_map.insert(sk, parse_yaml_node(lines, idx, ci)?);
                            } else {
                                item_map.insert(sk, Value::Null);
                            }
                        } else {
                            item_map.insert(sk, parse_yaml_scalar(sv)?);
                        }
                    } else {
                        break;
                    }
                }
                arr.push(Value::Object(item_map));
            } else {
                arr.push(parse_yaml_scalar(after_dash)?);
            }
        }
        Ok(Value::Array(arr))
    } else {
        let mut map = Map::new();
        while *idx < lines.len() {
            let (ind, txt) = lines[*idx];
            if ind < cur_indent {
                break;
            }
            if ind > cur_indent {
                break;
            }
            if txt.starts_with("- ") || txt == "-" {
                break;
            }
            let Some((k, v)) = split_yaml_kv(txt) else {
                return Err(format!("Invalid YAML mapping line: {txt}"));
            };
            *idx += 1;
            if v.is_empty() {
                if *idx < lines.len() && lines[*idx].0 > ind {
                    let child_indent = lines[*idx].0;
                    map.insert(k, parse_yaml_node(lines, idx, child_indent)?);
                } else {
                    map.insert(k, Value::Null);
                }
            } else {
                map.insert(k, parse_yaml_scalar(v)?);
            }
        }
        Ok(Value::Object(map))
    }
}

fn split_yaml_kv(s: &str) -> Option<(String, &str)> {
    let mut in_s = false;
    let mut in_d = false;
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' if !in_d => in_s = !in_s,
            b'"' if !in_s => in_d = !in_d,
            b':' if !in_s && !in_d && (i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace()) => {
                let raw_k = s[..i].trim();
                let clean_k = raw_k
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string();
                let val = s[i + 1..].trim();
                return Some((clean_k, val));
            }
            _ => {}
        }
    }
    None
}

fn parse_yaml_scalar(s: &str) -> Result<Value, String> {
    let t = s.trim();
    if t.starts_with('[') || t.starts_with('{') {
        return parse_js_or_json5(t, Path::new("."));
    }
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        return Ok(Value::String(t[1..t.len() - 1].to_string()));
    }
    match t {
        "true" | "True" | "TRUE" | "yes" | "on" => return Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" | "no" | "off" => return Ok(Value::Bool(false)),
        "null" | "Null" | "~" => return Ok(Value::Null),
        _ => {}
    }
    if let Ok(i) = t.parse::<i64>() {
        return Ok(Value::Number(i.into()));
    }
    if let Ok(f) = t.parse::<f64>() {
        if let Some(n) = serde_json::Number::from_f64(f) {
            return Ok(Value::Number(n));
        }
    }
    Ok(Value::String(t.to_string()))
}

// ============================================================================
// Lightweight Native TOML Parser (`ecosystem.toml` / `pm3.toml`)
// ============================================================================

pub fn parse_toml_to_json(raw: &str) -> Result<Value, String> {
    let mut root = Map::new();
    let mut cur_path: Vec<String> = Vec::new();
    let mut cur_is_array_elem = false;

    for raw_line in raw.lines() {
        let line = strip_yaml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") && line.ends_with("]]") && line.len() > 4 {
            let header = line[2..line.len() - 2].trim();
            cur_path = header.split('.').map(|s| s.trim().trim_matches('"').to_string()).collect();
            cur_is_array_elem = true;
            ensure_toml_array_elem(&mut root, &cur_path)?;
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            let header = line[1..line.len() - 1].trim();
            cur_path = header.split('.').map(|s| s.trim().trim_matches('"').to_string()).collect();
            cur_is_array_elem = false;
            ensure_toml_table(&mut root, &cur_path, false)?;
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("Invalid TOML line: {line}"));
        };
        let key = k.trim().trim_matches('"').trim_matches('\'').to_string();
        let val = parse_yaml_scalar(v.trim())?;
        let target = get_toml_target_mut(&mut root, &cur_path, cur_is_array_elem)?;
        target.insert(key, val);
    }
    Ok(Value::Object(root))
}

fn ensure_toml_array_elem(root: &mut Map<String, Value>, path: &[String]) -> Result<(), String> {
    if path.is_empty() {
        return Err("Empty TOML [[...]] path".to_string());
    }
    let mut cur = root;
    for seg in &path[..path.len() - 1] {
        let entry = cur
            .entry(seg.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        cur = match entry {
            Value::Object(m) => m,
            Value::Array(arr) => arr
                .last_mut()
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "Invalid TOML parent array".to_string())?,
            _ => return Err("TOML key conflict".to_string()),
        };
    }
    let last = &path[path.len() - 1];
    let arr_val = cur
        .entry(last.clone())
        .or_insert_with(|| Value::Array(Vec::new()));
    let arr = arr_val
        .as_array_mut()
        .ok_or_else(|| format!("'{last}' is not a TOML array"))?;
    arr.push(Value::Object(Map::new()));
    Ok(())
}

fn ensure_toml_table(
    root: &mut Map<String, Value>,
    path: &[String],
    _in_arr: bool,
) -> Result<(), String> {
    let mut cur = root;
    for seg in path {
        let entry = cur
            .entry(seg.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        cur = match entry {
            Value::Object(m) => m,
            Value::Array(arr) => arr
                .last_mut()
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "TOML table under empty array".to_string())?,
            _ => return Err("TOML table conflict".to_string()),
        };
    }
    Ok(())
}

fn get_toml_target_mut<'a>(
    root: &'a mut Map<String, Value>,
    path: &[String],
    in_arr: bool,
) -> Result<&'a mut Map<String, Value>, String> {
    let mut cur = root;
    for (idx, seg) in path.iter().enumerate() {
        let is_last = idx + 1 == path.len();
        let entry = cur
            .entry(seg.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        cur = match entry {
            Value::Object(m) => m,
            Value::Array(arr) => {
                if is_last && !in_arr && arr.is_empty() {
                    arr.push(Value::Object(Map::new()));
                }
                arr.last_mut()
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| "TOML array element missing".to_string())?
            }
            _ => return Err("TOML target conflict".to_string()),
        };
    }
    Ok(cur)
}

/// Auto-detects execution interpreter from script path when `interpreter == "auto"` or empty.
pub fn resolve_interpreter(script: &str, requested: &str, cwd: &Path) -> (String, bool) {
    let req = requested.trim();
    if !req.is_empty() && req != "auto" {
        if req.eq_ignore_ascii_case("none") || req.eq_ignore_ascii_case("binary") {
            return ("none".to_string(), false);
        }
        return (req.to_string(), true);
    }

    let script_path = if Path::new(script).is_absolute() {
        PathBuf::from(script)
    } else {
        cwd.join(script)
    };
    let ext = Path::new(script)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "js" | "mjs" | "cjs" => ("node".to_string(), true),
        "ts" | "mts" => {
            if which_in_path("bun").is_some() {
                ("bun".to_string(), true)
            } else if which_in_path("ts-node").is_some() {
                ("ts-node".to_string(), true)
            } else if which_in_path("deno").is_some() {
                ("deno".to_string(), true)
            } else {
                ("node".to_string(), true)
            }
        }
        "py" => {
            if which_in_path("python3").is_some() {
                ("python3".to_string(), true)
            } else {
                ("python".to_string(), true)
            }
        }
        "sh" | "bash" => ("bash".to_string(), true),
        "rb" => ("ruby".to_string(), true),
        "php" => ("php".to_string(), true),
        "pl" => ("perl".to_string(), true),
        "lua" => ("lua".to_string(), true),
        _ => {
            // Check if file exists and has `#!` shebang or ELF/Mach-O binary header
            if script_path.is_file() {
                ("none".to_string(), false)
            } else if script.contains(' ') || script.contains('|') || script.contains("&&") {
                // Command string like `pm3 start "./frpc -c frpc.toml" --name frpc`
                ("sh_inline".to_string(), false)
            } else {
                ("none".to_string(), false)
            }
        }
    }
}

pub fn which_in_path(bin: &str) -> Option<PathBuf> {
    if bin.contains('/') {
        let p = PathBuf::from(bin);
        return p.is_file().then_some(p);
    }
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
