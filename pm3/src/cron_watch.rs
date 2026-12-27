use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

// ============================================================================
// Lightweight 5-Field Cron Expression Evaluator (`cron_restart`)
// ============================================================================

#[derive(Debug, Clone)]
pub struct CronSchedule {
    minutes: u64,      // bits 0..59
    hours: u32,        // bits 0..23
    days_of_month: u32, // bits 1..31
    months: u16,       // bits 1..12
    days_of_week: u8,  // bits 0..6 (0 = Sunday)
}

impl CronSchedule {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let normalized = match expr.trim() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        let parts: Vec<&str> = normalized.split_whitespace().collect();
        // Also accept 6-field cron (ignoring leading seconds field if 6 tokens provided)
        let fields = if parts.len() == 6 {
            &parts[1..]
        } else if parts.len() == 5 {
            &parts[..]
        } else {
            return Err(format!(
                "Invalid cron expression '{expr}': expected 5 fields (min hour dom mon dow)"
            ));
        };

        let minutes = parse_cron_field(fields[0], 0, 59)?;
        let hours = parse_cron_field(fields[1], 0, 23)? as u32;
        let days_of_month = parse_cron_field(fields[2], 1, 31)? as u32;
        let months = parse_cron_field(fields[3], 1, 12)? as u16;
        let mut dow_bits = parse_cron_field(fields[4], 0, 7)? as u16;
        if (dow_bits & (1 << 7)) != 0 {
            dow_bits |= 1 << 0; // 7 == Sunday
            dow_bits &= !(1 << 7);
        }

        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week: dow_bits as u8,
        })
    }

    pub fn matches_local_now(&self) -> Option<i64> {
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut tm).is_null() {
                return None;
            }
            let min = tm.tm_min as u32;
            let hour = tm.tm_hour as u32;
            let dom = tm.tm_mday as u32;
            let mon = (tm.tm_mon + 1) as u32;
            let dow = tm.tm_wday as u32;

            let matched = ((self.minutes >> min) & 1 != 0)
                && ((self.hours >> hour) & 1 != 0)
                && ((self.days_of_month >> dom) & 1 != 0)
                && ((self.months >> mon) & 1 != 0)
                && ((self.days_of_week >> dow) & 1 != 0);

            if matched {
                Some(now / 60)
            } else {
                None
            }
        }
    }
}

fn parse_cron_field(field: &str, min_val: u32, max_val: u32) -> Result<u64, String> {
    let mut mask = 0u64;
    for part in field.split(',') {
        let (range_part, step) = if let Some((r, s)) = part.split_once('/') {
            let st: u32 = s
                .parse()
                .map_err(|_| format!("Invalid cron step '{s}'"))?;
            if st == 0 {
                return Err("Cron step cannot be 0".to_string());
            }
            (r, st)
        } else {
            (part, 1)
        };

        let (start, end) = if range_part == "*" {
            (min_val, max_val)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = parse_cron_atom(a)?;
            let sb = parse_cron_atom(b)?;
            if sa < min_val || sb > max_val || sa > sb {
                return Err(format!("Cron range '{range_part}' out of bounds"));
            }
            (sa, sb)
        } else {
            let v = parse_cron_atom(range_part)?;
            if v < min_val || v > max_val {
                return Err(format!("Cron value '{v}' out of bounds ({min_val}..{max_val})"));
            }
            (v, v)
        };

        let mut v = start;
        while v <= end {
            mask |= 1u64 << v;
            v += step;
        }
    }
    Ok(mask)
}

fn parse_cron_atom(s: &str) -> Result<u32, String> {
    if let Ok(v) = s.parse::<u32>() {
        return Ok(v);
    }
    match s.to_ascii_lowercase().as_str() {
        "sun" => Ok(0),
        "mon" => Ok(1),
        "tue" => Ok(2),
        "wed" => Ok(3),
        "thu" => Ok(4),
        "fri" => Ok(5),
        "sat" => Ok(6),
        "jan" => Ok(1),
        "feb" => Ok(2),
        "mar" => Ok(3),
        "apr" => Ok(4),
        "may" => Ok(5),
        "jun" => Ok(6),
        "jul" => Ok(7),
        "aug" => Ok(8),
        "sep" => Ok(9),
        "oct" => Ok(10),
        "nov" => Ok(11),
        "dec" => Ok(12),
        _ => Err(format!("Invalid cron token '{s}'")),
    }
}

// ============================================================================
// Zero-Polling File Watcher (`inotify` on Linux + fallback on macOS/BSD)
// ============================================================================

pub struct FileWatcher {
    #[cfg(target_os = "linux")]
    inotify_fd: i32,
    #[cfg(target_os = "linux")]
    wd_to_pm_ids: HashMap<i32, Vec<(u32, PathBuf)>>,
    #[cfg(target_os = "linux")]
    pm_ignores: HashMap<u32, Vec<String>>,
    #[cfg(not(target_os = "linux"))]
    mtimes: HashMap<u32, (Vec<PathBuf>, Vec<String>, u64)>,
}

impl FileWatcher {
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            Self {
                inotify_fd: fd,
                wd_to_pm_ids: HashMap::new(),
                pm_ignores: HashMap::new(),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {
                mtimes: HashMap::new(),
            }
        }
    }

    pub fn raw_fd(&self) -> Option<i32> {
        #[cfg(target_os = "linux")]
        {
            if self.inotify_fd >= 0 && !self.wd_to_pm_ids.is_empty() {
                Some(self.inotify_fd)
            } else {
                None
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    pub fn has_watches(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            !self.pm_ignores.is_empty()
        }
        #[cfg(not(target_os = "linux"))]
        {
            !self.mtimes.is_empty()
        }
    }

    pub fn register(&mut self, pm_id: u32, paths: &[PathBuf], ignores: &[String]) {
        self.unregister(pm_id);
        if paths.is_empty() {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if self.inotify_fd < 0 {
                return;
            }
            self.pm_ignores.insert(pm_id, ignores.to_vec());
            for p in paths {
                self.add_dir_recursive_linux(pm_id, p, ignores, 0);
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let snap = compute_tree_mtime_hash(paths, ignores);
            self.mtimes
                .insert(pm_id, (paths.to_vec(), ignores.to_vec(), snap));
        }
    }

    pub fn unregister(&mut self, pm_id: u32) {
        #[cfg(target_os = "linux")]
        {
            self.pm_ignores.remove(&pm_id);
            let mut empty_wds = Vec::new();
            for (&wd, owners) in &mut self.wd_to_pm_ids {
                owners.retain(|(id, _)| *id != pm_id);
                if owners.is_empty() {
                    empty_wds.push(wd);
                }
            }
            for wd in empty_wds {
                self.wd_to_pm_ids.remove(&wd);
                if self.inotify_fd >= 0 {
                    unsafe {
                        libc::inotify_rm_watch(self.inotify_fd, wd);
                    }
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.mtimes.remove(&pm_id);
        }
    }

    #[cfg(target_os = "linux")]
    fn add_dir_recursive_linux(
        &mut self,
        pm_id: u32,
        path: &Path,
        ignores: &[String],
        depth: usize,
    ) {
        if depth > 12 || should_ignore_path(path, ignores) {
            return;
        }
        let watch_target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        if let Ok(cstr) = std::ffi::CString::new(watch_target.to_string_lossy().as_bytes()) {
            let mask = libc::IN_MODIFY
                | libc::IN_CREATE
                | libc::IN_DELETE
                | libc::IN_MOVED_FROM
                | libc::IN_MOVED_TO
                | libc::IN_CLOSE_WRITE;
            let wd = unsafe { libc::inotify_add_watch(self.inotify_fd, cstr.as_ptr(), mask) };
            if wd >= 0 {
                let list = self.wd_to_pm_ids.entry(wd).or_default();
                if !list.iter().any(|(id, _)| *id == pm_id) {
                    list.push((pm_id, watch_target.to_path_buf()));
                }
            }
        }
        if path.is_dir() {
            if let Ok(rd) = fs::read_dir(path) {
                for entry in rd.flatten() {
                    let sub = entry.path();
                    if sub.is_dir() {
                        self.add_dir_recursive_linux(pm_id, &sub, ignores, depth + 1);
                    }
                }
            }
        }
    }

    /// Drains ready file change events and returns the set of `pm_id`s that were modified.
    pub fn drain_changed_pm_ids(&mut self) -> HashSet<u32> {
        let mut changed = HashSet::new();
        #[cfg(target_os = "linux")]
        {
            if self.inotify_fd < 0 {
                return changed;
            }
            let mut buf = [0u8; 4096];
            let mut new_dirs: Vec<(u32, PathBuf)> = Vec::new();
            loop {
                let n = unsafe {
                    libc::read(
                        self.inotify_fd,
                        buf.as_mut_ptr() as *mut libc::c_void,
                        buf.len(),
                    )
                };
                if n <= 0 {
                    break;
                }
                let n = n as usize;
                let mut offset = 0usize;
                let hdr_size = std::mem::size_of::<libc::inotify_event>();
                while offset + hdr_size <= n {
                    let ev = unsafe {
                        &*(buf.as_ptr().add(offset) as *const libc::inotify_event)
                    };
                    let name_len = ev.len as usize;
                    let file_name = if name_len > 0 && offset + hdr_size + name_len <= n {
                        let slice = &buf[offset + hdr_size..offset + hdr_size + name_len];
                        let nul_end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
                        std::str::from_utf8(&slice[..nul_end]).unwrap_or("")
                    } else {
                        ""
                    };

                    if let Some(owners) = self.wd_to_pm_ids.get(&ev.wd) {
                        for (pm_id, dir_path) in owners {
                            let full = if file_name.is_empty() {
                                dir_path.clone()
                            } else {
                                dir_path.join(file_name)
                            };
                            let ignores = self
                                .pm_ignores
                                .get(pm_id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            if !should_ignore_path(&full, ignores) {
                                changed.insert(*pm_id);
                                if (ev.mask & libc::IN_CREATE != 0)
                                    && (ev.mask & libc::IN_ISDIR != 0)
                                {
                                    new_dirs.push((*pm_id, full));
                                }
                            }
                        }
                    }
                    offset += hdr_size + name_len;
                }
            }
            for (pm_id, sub) in new_dirs {
                if let Some(ignores) = self.pm_ignores.get(&pm_id).cloned() {
                    self.add_dir_recursive_linux(pm_id, &sub, &ignores, 1);
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            for (&pm_id, (paths, ignores, prev_hash)) in &mut self.mtimes {
                let cur = compute_tree_mtime_hash(paths, ignores);
                if cur != *prev_hash {
                    *prev_hash = cur;
                    changed.insert(pm_id);
                }
            }
        }
        changed
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        {
            if self.inotify_fd >= 0 {
                unsafe {
                    libc::close(self.inotify_fd);
                }
            }
        }
    }
}

fn should_ignore_path(path: &Path, patterns: &[String]) -> bool {
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if fname.starts_with('.') && fname.contains(".pm3tmp.") {
        return true;
    }
    let full = path.to_string_lossy();
    for pat in patterns {
        let p = pat.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(ext) = p.strip_prefix("*.") {
            if fname.ends_with(&format!(".{ext}")) {
                return true;
            }
        } else if fname == p || full.contains(&format!("/{p}/")) || full.ends_with(&format!("/{p}")) {
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn compute_tree_mtime_hash(paths: &[PathBuf], ignores: &[String]) -> u64 {
    use std::time::UNIX_EPOCH;
    let mut acc = 1469598103934665603u64;
    fn walk(p: &Path, ignores: &[String], depth: usize, acc: &mut u64) {
        if depth > 8 || should_ignore_path(p, ignores) {
            return;
        }
        if let Ok(md) = fs::metadata(p) {
            if let Ok(mt) = md.modified() {
                let ns = mt.duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
                *acc = (*acc ^ ns).wrapping_mul(1099511628211);
            }
            if md.is_dir() {
                if let Ok(rd) = fs::read_dir(p) {
                    for e in rd.flatten() {
                        walk(&e.path(), ignores, depth + 1, acc);
                    }
                }
            }
        }
    }
    for p in paths {
        walk(p, ignores, 0, &mut acc);
    }
    acc
}
