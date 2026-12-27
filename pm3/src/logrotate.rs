use crate::backup::LogRotateSettings;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

/// Formats the current local timestamp for `--time` / `log_date_format` and rotated filenames.
pub fn local_timestamp_str(for_filename: bool) -> String {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return "1970-01-01_00-00-00".to_string();
        }
        let year = tm.tm_year + 1900;
        let mon = tm.tm_mon + 1;
        let day = tm.tm_mday;
        let hour = tm.tm_hour;
        let min = tm.tm_min;
        let sec = tm.tm_sec;
        if for_filename {
            format!("{year:04}-{mon:02}-{day:02}_{hour:02}-{min:02}-{sec:02}")
        } else {
            format!("{year:04}-{mon:02}-{day:02}T{hour:02}:{min:02}:{sec:02}")
        }
    }
}

/// Checks a set of log files against `LogRotateSettings` and rotates + truncates in-place when `size >= max_size_bytes`.
/// Because child log FDs are opened with `O_APPEND`, truncating in place (`set_len(0)`) is safe and zero-downtime.
pub fn rotate_logs_if_needed(log_files: &[PathBuf], settings: &LogRotateSettings) {
    if !settings.enabled || settings.max_size_bytes == 0 {
        return;
    }
    for log_path in log_files {
        if log_path == Path::new("/dev/null") || !log_path.is_file() {
            continue;
        }
        let Ok(meta) = fs::metadata(log_path) else {
            continue;
        };
        if meta.len() < settings.max_size_bytes {
            continue;
        }
        let _ = rotate_single_log(log_path, settings);
    }
}

fn rotate_single_log(log_path: &Path, settings: &LogRotateSettings) -> io::Result<()> {
    let parent = log_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = log_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("app");
    let ts = local_timestamp_str(true);
    let archive_name = if settings.compress {
        format!("{stem}__{ts}.log.gz")
    } else {
        format!("{stem}__{ts}.log")
    };
    let archive_path = parent.join(archive_name);

    {
        let mut src = File::open(log_path)?;
        let dst = File::create(&archive_path)?;
        let mut buf = [0u8; 32 * 1024];
        if settings.compress {
            let mut gz = GzEncoder::new(dst, Compression::fast());
            loop {
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                gz.write_all(&buf[..n])?;
            }
            gz.finish()?;
        } else {
            let mut writer = io::BufWriter::new(dst);
            loop {
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                writer.write_all(&buf[..n])?;
            }
            writer.flush()?;
        }
    }

    // Truncate live log file in-place (`O_APPEND` guarantees subsequent child writes start at 0)
    if let Ok(live) = OpenOptions::new().write(true).open(log_path) {
        let _ = live.set_len(0);
    }

    // Enforce retention limit
    prune_rotated_archives(parent, stem, settings.retain);
    Ok(())
}

fn prune_rotated_archives(dir: &Path, stem: &str, retain: usize) {
    let prefix = format!("{stem}__");
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut matching: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .map(|n| n.starts_with(&prefix) && (n.ends_with(".log") || n.ends_with(".log.gz")))
                .unwrap_or(false)
        })
        .collect();
    matching.sort();
    if retain == 0 {
        for p in matching {
            let _ = fs::remove_file(p);
        }
    } else if matching.len() > retain {
        let to_remove = matching.len() - retain;
        for p in matching.into_iter().take(to_remove) {
            let _ = fs::remove_file(p);
        }
    }
}

/// Spawns a lightweight line-decorating forwarder ONLY when `--time` (`log_date_format`) or `log_type: "json"` is enabled.
pub fn spawn_formatted_log_pump<R: Read + Send + 'static>(
    reader: R,
    target_path: PathBuf,
    combined_path: Option<PathBuf>,
    app_name: String,
    pm_id: u32,
    stream_type: &'static str,
    json_mode: bool,
) {
    std::thread::Builder::new()
        .name(format!("pm3-log-{pm_id}"))
        .stack_size(64 * 1024) // Ultra-tiny 64KB thread stack for minimal virtual/RSS memory!
        .spawn(move || {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&target_path)
                .ok();
            let mut combined = combined_path.and_then(|cp| {
                if cp == target_path {
                    None
                } else {
                    OpenOptions::new().create(true).append(true).open(cp).ok()
                }
            });

            let mut br = BufReader::with_capacity(8192, reader);
            let mut line = String::new();
            while let Ok(n) = br.read_line(&mut line) {
                if n == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
                let ts = local_timestamp_str(false);
                let formatted = if json_mode {
                    serde_json::json!({
                        "message": trimmed,
                        "timestamp": ts,
                        "type": stream_type,
                        "process_id": pm_id,
                        "app_name": app_name,
                    })
                    .to_string()
                        + "\n"
                } else {
                    format!("{ts}: {trimmed}\n")
                };
                if let Some(ref mut f) = file {
                    let _ = f.write_all(formatted.as_bytes());
                }
                if let Some(ref mut cf) = combined {
                    let _ = cf.write_all(formatted.as_bytes());
                }
                line.clear();
            }
        })
        .ok();
}
