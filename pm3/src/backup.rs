use crate::config::value_to_ecosystem;
use crate::model::{parse_byte_size, AppSpec};
use crate::paths::{now_epoch_ms, write_atomic, PmPaths};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// `module_conf.json` settings compatible with PM2 (`pm2-logrotate` & custom module keys).
#[derive(Debug, Clone)]
pub struct LogRotateSettings {
    pub enabled: bool,
    pub max_size_bytes: u64,
    pub retain: usize,
    pub compress: bool,
    pub worker_interval_secs: u64,
}

impl Default for LogRotateSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_size_bytes: 10 * 1024 * 1024, // 10M default (same as pm2-logrotate)
            retain: 30,
            compress: true,
            worker_interval_secs: 30,
        }
    }
}

pub fn read_module_conf(paths: &PmPaths) -> Value {
    if let Ok(raw) = fs::read_to_string(&paths.module_conf_file) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            if v.is_object() {
                return v;
            }
        }
    }
    Value::Object(Map::new())
}

pub fn write_module_conf(paths: &PmPaths, val: &Value) -> Result<(), String> {
    let pretty = serde_json::to_vec_pretty(val).map_err(|e| e.to_string())?;
    write_atomic(&paths.module_conf_file, &pretty).map_err(|e| e.to_string())
}

/// Reads `pm2-logrotate` (or `pm3-logrotate`) configuration directly from `~/.pm2/module_conf.json`.
pub fn load_logrotate_settings(paths: &PmPaths) -> LogRotateSettings {
    let mut cfg = LogRotateSettings::default();
    let conf = read_module_conf(paths);
    let Some(root) = conf.as_object() else {
        return cfg;
    };
    let section = root
        .get("pm3-logrotate")
        .or_else(|| root.get("pm2-logrotate"))
        .and_then(Value::as_object);
    if let Some(sec) = section {
        if let Some(en) = sec.get("enabled").and_then(|v| {
            v.as_bool()
                .or_else(|| v.as_str().map(|s| s == "true" || s == "1"))
        }) {
            cfg.enabled = en;
        }
        if let Some(ms) = sec.get("max_size") {
            if let Some(b) = ms
                .as_u64()
                .or_else(|| ms.as_str().and_then(parse_byte_size))
            {
                if b >= 1024 {
                    cfg.max_size_bytes = b;
                }
            }
        }
        if let Some(ret) = sec.get("retain").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        }) {
            cfg.retain = ret as usize;
        }
        if let Some(comp) = sec.get("compress").and_then(|v| {
            v.as_bool()
                .or_else(|| v.as_str().map(|s| s == "true" || s == "1"))
        }) {
            cfg.compress = comp;
        }
        if let Some(wi) = sec.get("workerInterval").and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        }) {
            cfg.worker_interval_secs = wi.max(5);
        }
    }
    cfg
}

/// Sets a `module:key` or `key` entry in `~/.pm2/module_conf.json` (100% compatible with `pm2 set`).
pub fn set_conf_key(paths: &PmPaths, full_key: &str, value_str: &str) -> Result<(), String> {
    let mut conf = read_module_conf(paths);
    let root = conf.as_object_mut().unwrap();
    let parsed_val = if value_str == "true" {
        Value::Bool(true)
    } else if value_str == "false" {
        Value::Bool(false)
    } else if let Ok(n) = value_str.parse::<i64>() {
        Value::Number(n.into())
    } else {
        Value::String(value_str.to_string())
    };

    if let Some((module, key)) = full_key.split_once(':').or_else(|| full_key.split_once('.')) {
        let sec = root
            .entry(module.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !sec.is_object() {
            *sec = Value::Object(Map::new());
        }
        sec.as_object_mut()
            .unwrap()
            .insert(key.to_string(), parsed_val);
    } else {
        root.insert(full_key.to_string(), parsed_val);
    }
    write_module_conf(paths, &conf)
}

pub fn unset_conf_key(paths: &PmPaths, full_key: &str) -> Result<bool, String> {
    let mut conf = read_module_conf(paths);
    let root = conf.as_object_mut().unwrap();
    let removed =
        if let Some((module, key)) = full_key.split_once(':').or_else(|| full_key.split_once('.')) {
            root.get_mut(module)
                .and_then(Value::as_object_mut)
                .and_then(|m| m.remove(key))
                .is_some()
        } else {
            root.remove(full_key).is_some()
        };
    if removed {
        write_module_conf(paths, &conf)?;
    }
    Ok(removed)
}

/// Serializes managed processes into canonical PM2 `dump.pm2` format, rotating `dump.pm2` -> `dump.pm2.bak`.
pub fn save_pm2_dump(
    paths: &PmPaths,
    dump_entries: &[Value],
    snapshot_name: Option<&str>,
) -> Result<PathBuf, String> {
    paths.ensure_dirs().map_err(|e| e.to_string())?;
    let payload = serde_json::to_vec_pretty(dump_entries).map_err(|e| e.to_string())?;

    if paths.dump_file.is_file() {
        let _ = fs::copy(&paths.dump_file, &paths.dump_bak_file);
    }
    write_atomic(&paths.dump_file, &payload)
        .map_err(|e| format!("Failed writing {}: {e}", paths.dump_file.display()))?;

    if let Some(snap) = snapshot_name {
        let safe = crate::paths::sanitize_filename(snap);
        let snap_path = paths.backups_dir.join(format!("{safe}.dump.pm2"));
        write_atomic(&snap_path, &payload)
            .map_err(|e| format!("Failed writing snapshot {}: {e}", snap_path.display()))?;
        return Ok(snap_path);
    }
    Ok(paths.dump_file.clone())
}

/// Loads `AppSpec` list from `dump.pm2`, falling back automatically to `dump.pm2.bak` if `dump.pm2` is missing or corrupt.
pub fn load_pm2_dump(paths: &PmPaths, custom_path: Option<&Path>) -> Result<(Vec<AppSpec>, PathBuf), String> {
    let candidates: Vec<PathBuf> = if let Some(p) = custom_path {
        if p.is_file() {
            vec![p.to_path_buf()]
        } else {
            let in_backups = paths
                .backups_dir
                .join(format!("{}.dump.pm2", p.to_string_lossy()));
            vec![p.to_path_buf(), in_backups]
        }
    } else {
        vec![paths.dump_file.clone(), paths.dump_bak_file.clone()]
    };

    let mut last_err = String::from("No dump.pm2 or dump.pm2.bak found");
    for cand in candidates {
        if !cand.is_file() {
            continue;
        }
        match fs::read_to_string(&cand) {
            Ok(raw) => {
                if raw.trim().is_empty() {
                    last_err = format!("{} is empty", cand.display());
                    continue;
                }
                match serde_json::from_str::<Value>(&raw) {
                    Ok(val) => {
                        let base = cand.parent().unwrap_or_else(|| Path::new("."));
                        let eco = value_to_ecosystem(&val, base)?;
                        return Ok((eco.apps, cand));
                    }
                    Err(e) => {
                        last_err = format!("Corrupt JSON in {}: {e}", cand.display());
                    }
                }
            }
            Err(e) => last_err = format!("Could not read {}: {e}", cand.display()),
        }
    }
    Err(last_err)
}

/// Portable full backup bundle (`.pm3bak.gz`) containing `dump.pm2`, `dump.pm2.bak`, `module_conf.json`, and optional log tails.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableBackupBundle {
    pub format: String,
    pub created_at_ms: u64,
    pub hostname: String,
    pub pm_home: String,
    pub dump_pm2: Option<Value>,
    pub dump_pm2_bak: Option<Value>,
    pub module_conf: Value,
    pub logs_tail: BTreeMap<String, String>,
}

pub fn create_portable_backup(
    paths: &PmPaths,
    output_path: Option<&Path>,
    include_logs: bool,
) -> Result<PathBuf, String> {
    paths.ensure_dirs().map_err(|e| e.to_string())?;
    let ts = now_epoch_ms();
    let target = match output_path {
        Some(p) => p.to_path_buf(),
        None => paths.backups_dir.join(format!("pm3-backup-{ts}.pm3bak.gz")),
    };

    let dump_pm2 = fs::read_to_string(&paths.dump_file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let dump_pm2_bak = fs::read_to_string(&paths.dump_bak_file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let module_conf = read_module_conf(paths);

    let mut logs_tail = BTreeMap::new();
    if include_logs {
        if let Ok(entries) = fs::read_dir(&paths.logs_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|s| s.to_str()) == Some("log") {
                    if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
                        if let Ok(tail) = read_last_bytes(&p, 64 * 1024) {
                            logs_tail.insert(fname.to_string(), tail);
                        }
                    }
                }
            }
        }
    }

    let hostname = fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "localhost".to_string());

    let bundle = PortableBackupBundle {
        format: "pm3-portable-backup-v1".to_string(),
        created_at_ms: ts,
        hostname,
        pm_home: paths.home.to_string_lossy().into_owned(),
        dump_pm2,
        dump_pm2_bak,
        module_conf,
        logs_tail,
    };

    let json_bytes = serde_json::to_vec_pretty(&bundle).map_err(|e| e.to_string())?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let f = File::create(&target).map_err(|e| format!("Cannot create {}: {e}", target.display()))?;
    let mut gz = GzEncoder::new(f, Compression::default());
    gz.write_all(&json_bytes).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())?;
    Ok(target)
}

pub fn restore_portable_backup(
    paths: &PmPaths,
    archive_path: &Path,
    restore_logs: bool,
) -> Result<PortableBackupBundle, String> {
    paths.ensure_dirs().map_err(|e| e.to_string())?;
    let f = File::open(archive_path)
        .map_err(|e| format!("Cannot open backup {}: {e}", archive_path.display()))?;
    let mut gz = GzDecoder::new(f);
    let mut json_bytes = Vec::new();
    gz.read_to_end(&mut json_bytes)
        .map_err(|e| format!("Invalid gzip backup archive: {e}"))?;
    let bundle: PortableBackupBundle = serde_json::from_slice(&json_bytes)
        .map_err(|e| format!("Invalid backup JSON structure: {e}"))?;

    if let Some(ref bak) = bundle.dump_pm2_bak {
        let b = serde_json::to_vec_pretty(bak).map_err(|e| e.to_string())?;
        write_atomic(&paths.dump_bak_file, &b).map_err(|e| e.to_string())?;
    }
    if let Some(ref dump) = bundle.dump_pm2 {
        let b = serde_json::to_vec_pretty(dump).map_err(|e| e.to_string())?;
        write_atomic(&paths.dump_file, &b).map_err(|e| e.to_string())?;
    }
    write_module_conf(paths, &bundle.module_conf)?;

    if restore_logs {
        for (fname, content) in &bundle.logs_tail {
            let safe = crate::paths::sanitize_filename(fname);
            let target = paths.logs_dir.join(safe);
            if !target.exists() {
                let _ = write_atomic(&target, content.as_bytes());
            }
        }
    }
    Ok(bundle)
}

fn read_last_bytes(path: &Path, max_bytes: u64) -> std::io::Result<String> {
    use std::io::{Seek, SeekFrom};
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    if len > max_bytes {
        f.seek(SeekFrom::End(-(max_bytes as i64)))?;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}
