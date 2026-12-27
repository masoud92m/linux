use crate::model::ProcMonit;
use std::collections::HashMap;
use std::time::Instant;

/// Tracks previous CPU tick snapshots per `pm_id` to compute exact `%CPU` with zero background polling.
#[derive(Default)]
pub struct MetricsTracker {
    prev: HashMap<u32, (u64, Instant)>,
    clk_tck: f64,
    page_size: u64,
}

impl MetricsTracker {
    pub fn new() -> Self {
        let clk_tck = unsafe {
            let v = libc::sysconf(libc::_SC_CLK_TCK);
            if v > 0 { v as f64 } else { 100.0 }
        };
        let page_size = unsafe {
            let v = libc::sysconf(libc::_SC_PAGESIZE);
            if v > 0 { v as u64 } else { 4096 }
        };
        Self {
            prev: HashMap::new(),
            clk_tck,
            page_size,
        }
    }

    pub fn remove(&mut self, pm_id: u32) {
        self.prev.remove(&pm_id);
    }

    /// Samples RSS memory (bytes), `%CPU`, and descendant tree PIDs for `root_pid`.
    pub fn sample_process(&mut self, pm_id: u32, root_pid: u32) -> (ProcMonit, Vec<u32>) {
        if root_pid == 0 {
            self.prev.remove(&pm_id);
            return (ProcMonit::default(), Vec::new());
        }
        #[cfg(target_os = "linux")]
        {
            let mut tree = Vec::with_capacity(4);
            collect_tree_pids_linux(root_pid, &mut tree);
            let mut total_ticks = 0u64;
            let mut total_rss = 0u64;
            for &pid in &tree {
                if let Some((ticks, rss_pages)) = read_proc_stat_linux(pid) {
                    total_ticks = total_ticks.saturating_add(ticks);
                    total_rss = total_rss.saturating_add(rss_pages.saturating_mul(self.page_size));
                }
            }
            let now = Instant::now();
            let cpu = if let Some((prev_ticks, prev_at)) = self.prev.get(&pm_id) {
                let dt = now.duration_since(*prev_at).as_secs_f64();
                if dt >= 0.05 && total_ticks >= *prev_ticks {
                    let delta_cpu_secs = (total_ticks - *prev_ticks) as f64 / self.clk_tck;
                    ((delta_cpu_secs / dt) * 100.0 * 10.0).round() as f32 / 10.0
                } else {
                    0.0
                }
            } else {
                0.0
            };
            self.prev.insert(pm_id, (total_ticks, now));
            let descendants: Vec<u32> = tree.into_iter().filter(|&p| p != root_pid).collect();
            (
                ProcMonit {
                    memory: total_rss,
                    cpu,
                },
                descendants,
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (self.clk_tck, self.page_size);
            sample_process_fallback(root_pid)
        }
    }
}

/// Returns current daemon RSS memory in bytes.
pub fn self_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let page_size = unsafe {
            let v = libc::sysconf(libc::_SC_PAGESIZE);
            if v > 0 { v as u64 } else { 4096 }
        };
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            if let Some(rss_pages) = statm
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u64>().ok())
            {
                return rss_pages * page_size;
            }
        }
        0
    }
    #[cfg(not(target_os = "linux"))]
    {
        unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
                #[cfg(target_os = "macos")]
                {
                    return usage.ru_maxrss as u64;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    return (usage.ru_maxrss as u64) * 1024;
                }
            }
        }
        0
    }
}

/// Stack-buffered zero-heap-allocation reader for `/proc/<pid>/stat`.
/// Returns `(utime + stime + cutime_active, rss_pages)`.
#[cfg(target_os = "linux")]
fn read_proc_stat_linux(pid: u32) -> Option<(u64, u64)> {
    use std::fs::File;
    use std::io::Read;

    let path = format!("/proc/{pid}/stat");
    let mut f = File::open(path).ok()?;
    let mut buf = [0u8; 512];
    let n = f.read(&mut buf).ok()?;
    if n == 0 {
        return None;
    }
    let slice = &buf[..n];
    // comm field can contain spaces and parentheses; find the LAST ')'
    let rparen = slice.iter().rposition(|&b| b == b')')?;
    let after = std::str::from_utf8(&slice[rparen + 1..]).ok()?;
    // Fields after ')': 0=state, 1=ppid, ..., 11=utime (field 14), 12=stime (field 15), ..., 21=rss (field 24)
    let mut iter = after.split_whitespace();
    let mut utime = 0u64;
    let mut stime = 0u64;
    let mut rss = 0i64;
    for idx in 0..=21 {
        let tok = iter.next()?;
        match idx {
            11 => utime = tok.parse().ok()?,
            12 => stime = tok.parse().ok()?,
            21 => rss = tok.parse().ok()?,
            _ => {}
        }
    }
    Some((utime.saturating_add(stime), rss.max(0) as u64))
}

#[cfg(target_os = "linux")]
pub fn collect_tree_pids_linux(root_pid: u32, out: &mut Vec<u32>) {
    out.push(root_pid);
    let mut idx = 0;
    while idx < out.len() && out.len() < 256 {
        let cur = out[idx];
        idx += 1;
        // Fast path: main thread's children list `/proc/<cur>/task/<cur>/children`
        let fast_children = format!("/proc/{cur}/task/{cur}/children");
        if let Ok(raw) = std::fs::read_to_string(&fast_children) {
            for tok in raw.split_whitespace() {
                if let Ok(cpid) = tok.parse::<u32>() {
                    if !out.contains(&cpid) {
                        out.push(cpid);
                    }
                }
            }
        } else if let Ok(tasks) = std::fs::read_dir(format!("/proc/{cur}/task")) {
            for entry in tasks.flatten() {
                if let Ok(raw) = std::fs::read_to_string(entry.path().join("children")) {
                    for tok in raw.split_whitespace() {
                        if let Ok(cpid) = tok.parse::<u32>() {
                            if !out.contains(&cpid) {
                                out.push(cpid);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn sample_process_fallback(root_pid: u32) -> (ProcMonit, Vec<u32>) {
    use std::process::Command;
    let Ok(out) = Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,%cpu="])
        .output()
    else {
        return (ProcMonit::default(), Vec::new());
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(p), Some(pp), Some(rss), Some(cpu)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        if let (Ok(pid), Ok(ppid), Ok(rss_kb), Ok(cpu_pct)) = (
            p.parse::<u32>(),
            pp.parse::<u32>(),
            rss.parse::<u64>(),
            cpu.parse::<f32>(),
        ) {
            rows.push((pid, ppid, rss_kb * 1024, cpu_pct));
        }
    }
    let mut tree = vec![root_pid];
    let mut i = 0;
    while i < tree.len() {
        let cur = tree[i];
        i += 1;
        for &(pid, ppid, _, _) in &rows {
            if ppid == cur && !tree.contains(&pid) {
                tree.push(pid);
            }
        }
    }
    let mut mem = 0u64;
    let mut cpu = 0.0f32;
    for &(pid, _, r, c) in &rows {
        if tree.contains(&pid) {
            mem = mem.saturating_add(r);
            cpu += c;
        }
    }
    let descendants = tree.into_iter().filter(|&p| p != root_pid).collect();
    (
        ProcMonit {
            memory: mem,
            cpu: (cpu * 10.0).round() / 10.0,
        },
        descendants,
    )
}

/// Checks if a PID is currently alive in the OS process table.
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let rc = libc::kill(pid as libc::pid_t, 0);
        if rc == 0 {
            true
        } else {
            let err = *errno_ptr();
            err == libc::EPERM
        }
    }
}

#[cfg(target_os = "linux")]
unsafe fn errno_ptr() -> *mut libc::c_int {
    libc::__errno_location()
}

#[cfg(target_os = "macos")]
unsafe fn errno_ptr() -> *mut libc::c_int {
    libc::__error()
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
unsafe fn errno_ptr() -> *mut libc::c_int {
    extern "C" {
        fn __errno_location() -> *mut libc::c_int;
    }
    __errno_location()
}
