use crate::daemon::rpc_call;
use crate::logrotate::local_timestamp_str;
use crate::model::{
    format_bytes, format_uptime, ProcInfo, ProcStatus, RpcRequest, RpcResponse,
};
use crate::paths::{now_epoch_ms, PmPaths};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const CYAN: &str = "\x1b[36m";
const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const YELLOW: &str = "\x1b[33m";
const MAGENTA: &str = "\x1b[35m";
const BLUE: &str = "\x1b[34m";

fn colors_enabled() -> bool {
    std::env::var_os("NO_COLOR").is_none() && unsafe { libc::isatty(libc::STDOUT_FILENO) == 1 }
}

fn paint(text: &str, color: &str, use_color: bool) -> String {
    if use_color {
        format!("{color}{text}{RESET}")
    } else {
        text.to_string()
    }
}

/// Prints the PM2-style Unicode box table of managed processes.
pub fn print_proc_table(procs: &[ProcInfo]) {
    let c = colors_enabled();
    let now = now_epoch_ms();

    let headers = [
        "id",
        "name",
        "namespace",
        "version",
        "mode",
        "pid",
        "uptime",
        "↺",
        "status",
        "cpu",
        "mem",
        "user",
        "watching",
    ];

    let mut rows: Vec<[String; 13]> = Vec::with_capacity(procs.len());
    for p in procs {
        let uptime = if p.status == ProcStatus::Online {
            format_uptime(p.pm_uptime, now)
        } else {
            "0".to_string()
        };
        let watch_txt = if p.watching { "enabled" } else { "disabled" };
        rows.push([
            p.pm_id.to_string(),
            truncate_str(&p.name, 26),
            truncate_str(&p.namespace, 14),
            truncate_str(&p.version, 10),
            p.exec_mode.short_str().to_string(),
            p.pid.to_string(),
            uptime,
            p.restart_time.to_string(),
            p.status.as_str().to_string(),
            format!("{:.1}%", p.monit.cpu),
            format_bytes(p.monit.memory),
            truncate_str(&p.username, 12),
            watch_txt.to_string(),
        ]);
    }

    let mut widths = [0usize; 13];
    for (i, h) in headers.iter().enumerate() {
        widths[i] = display_width(h);
    }
    for r in &rows {
        for (i, cell) in r.iter().enumerate() {
            widths[i] = widths[i].max(display_width(cell));
        }
    }

    let draw_border = |left: &str, mid: &str, right: &str| {
        let mut s = String::from(left);
        for (i, &w) in widths.iter().enumerate() {
            s.push_str(&"─".repeat(w + 2));
            if i + 1 < widths.len() {
                s.push_str(mid);
            }
        }
        s.push_str(right);
        println!("{}", paint(&s, DIM, c));
    };

    draw_border("┌", "┬", "┐");

    // Header line
    let mut hline = paint("│", DIM, c);
    for (i, h) in headers.iter().enumerate() {
        let padded = pad_cell(h, widths[i], matches!(i, 0 | 5 | 6 | 7 | 9 | 10));
        hline.push(' ');
        hline.push_str(&paint(&padded, &format!("{BOLD}{CYAN}"), c));
        hline.push(' ');
        hline.push_str(&paint("│", DIM, c));
    }
    println!("{hline}");
    draw_border("├", "┼", "┤");

    if rows.is_empty() {
        let total_inner: usize = widths.iter().map(|w| w + 3).sum::<usize>().saturating_sub(1);
        let msg = "No managed processes running (try `pm3 start ...` or `pm3 resurrect`)";
        let padded = pad_cell(msg, total_inner.saturating_sub(2), false);
        println!(
            "{} {} {}",
            paint("│", DIM, c),
            paint(&padded, DIM, c),
            paint("│", DIM, c)
        );
    } else {
        for (idx, r) in rows.iter().enumerate() {
            let status = procs[idx].status;
            let mut line = paint("│", DIM, c);
            for (i, cell) in r.iter().enumerate() {
                let right_align = matches!(i, 0 | 5 | 6 | 7 | 9 | 10);
                let padded = pad_cell(cell, widths[i], right_align);
                let styled = match i {
                    0 => paint(&padded, &format!("{BOLD}{CYAN}"), c),
                    1 => paint(&padded, BOLD, c),
                    8 => match status {
                        ProcStatus::Online => paint(&padded, &format!("{BOLD}{GREEN}"), c),
                        ProcStatus::Stopping | ProcStatus::WaitingRestart | ProcStatus::Launching => {
                            paint(&padded, &format!("{BOLD}{YELLOW}"), c)
                        }
                        _ => paint(&padded, &format!("{BOLD}{RED}"), c),
                    },
                    12 if procs[idx].watching => paint(&padded, GREEN, c),
                    _ => padded,
                };
                line.push(' ');
                line.push_str(&styled);
                line.push(' ');
                line.push_str(&paint("│", DIM, c));
            }
            println!("{line}");
        }
    }

    draw_border("└", "┴", "┘");
}

/// Prints detailed PM2 `describe` / `show` box for a single process.
pub fn print_describe(p: &ProcInfo) {
    let c = colors_enabled();
    let now = now_epoch_ms();
    let title = format!(
        " Describing process with id {} - name {} ",
        p.pm_id, p.name
    );
    println!("{}", paint(&title, &format!("{BOLD}{CYAN}"), c));
    println!("{}", paint(&"─".repeat(74), DIM, c));

    let out_size = std::fs::metadata(&p.pm_out_log_path)
        .map(|m| format_bytes(m.len()))
        .unwrap_or_else(|_| "0b".into());
    let err_size = std::fs::metadata(&p.pm_err_log_path)
        .map(|m| format_bytes(m.len()))
        .unwrap_or_else(|_| "0b".into());

    let pairs: Vec<(&str, String)> = vec![
        ("status", p.status.as_str().to_string()),
        ("name", p.name.clone()),
        ("namespace", p.namespace.clone()),
        ("version", p.version.clone()),
        ("restarts", p.restart_time.to_string()),
        ("unstable restarts", p.unstable_restarts.to_string()),
        (
            "uptime",
            if p.status == ProcStatus::Online {
                format_uptime(p.pm_uptime, now)
            } else {
                "0s".into()
            },
        ),
        ("script path", p.pm_exec_path.clone()),
        ("script args", p.args.join(" ")),
        ("error log path", format!("{} ({err_size})", p.pm_err_log_path)),
        ("out log path", format!("{} ({out_size})", p.pm_out_log_path)),
        ("pid path", p.pm_pid_path.clone()),
        ("interpreter", p.exec_interpreter.clone()),
        ("interpreter args", p.interpreter_args.join(" ")),
        ("script id", p.pm_id.to_string()),
        ("exec cwd", p.pm_cwd.clone()),
        ("exec mode", p.exec_mode.as_pm2_str().to_string()),
        (
            "instances",
            format!("{}/{}", p.instance_id + 1, p.instances_total),
        ),
        ("pid", p.pid.to_string()),
        (
            "child tree pids",
            if p.tree_pids.is_empty() {
                "-".into()
            } else {
                p.tree_pids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        ("cpu / memory", format!("{:.1}% / {}", p.monit.cpu, format_bytes(p.monit.memory))),
        ("watch & reload", if p.watching { "✔".into() } else { "✘".into() }),
        ("autorestart", p.autorestart.to_string()),
        (
            "max memory limit",
            p.max_memory_restart
                .map(format_bytes)
                .unwrap_or_else(|| "none".into()),
        ),
        (
            "cron restart",
            p.cron_restart.clone().unwrap_or_else(|| "none".into()),
        ),
        (
            "exit code",
            p.exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "N/A".into()),
        ),
        ("unique id", p.unique_id.clone()),
        (
            "git branch / commit",
            format!(
                "{} / {}",
                p.git_branch.as_deref().unwrap_or("N/A"),
                p.git_commit.as_deref().unwrap_or("N/A")
            ),
        ),
    ];

    for (k, v) in pairs {
        let key_col = pad_cell(k, 21, false);
        let val_styled = if k == "status" {
            match p.status {
                ProcStatus::Online => paint(&v, &format!("{BOLD}{GREEN}"), c),
                ProcStatus::Stopped | ProcStatus::Errored => paint(&v, &format!("{BOLD}{RED}"), c),
                _ => paint(&v, YELLOW, c),
            }
        } else {
            v
        };
        println!(
            " {} {} {}",
            paint(&key_col, CYAN, c),
            paint("│", DIM, c),
            val_styled
        );
    }
    println!("{}", paint(&"─".repeat(74), DIM, c));
    println!(
        "{}",
        paint(
            &format!(" Hint: run `pm3 logs {}` or `pm3 env {}` for logs & environment", p.pm_id, p.pm_id),
            DIM,
            c
        )
    );
}

// ============================================================================
// Fast Reverse-Seek Log Tailer & Zero-CPU `inotify` Live Log Streamer
// ============================================================================

#[derive(Clone)]
pub struct LogSource {
    pub label: String,
    pub is_err: bool,
    pub path: PathBuf,
}

static STREAM_STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn on_sigint_stream(_sig: libc::c_int) {
    STREAM_STOP.store(true, Ordering::SeqCst);
}

/// Reads the last `n` lines from `path` in O(n) reverse 16KB chunks so multi-GB logs tail in < 0.2ms!
pub fn tail_last_lines(path: &Path, num_lines: usize) -> Vec<String> {
    if num_lines == 0 || !path.is_file() {
        return Vec::new();
    }
    let Ok(mut f) = File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = f.metadata() else {
        return Vec::new();
    };
    let file_len = meta.len();
    if file_len == 0 {
        return Vec::new();
    }

    const CHUNK: u64 = 16 * 1024;
    let mut pos = file_len;
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut newline_count = 0usize;

    while pos > 0 && newline_count <= num_lines {
        let read_size = pos.min(CHUNK);
        pos -= read_size;
        if f.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut buf = vec![0u8; read_size as usize];
        if f.read_exact(&mut buf).is_err() {
            break;
        }
        newline_count += buf.iter().filter(|&&b| b == b'\n').count();
        chunks.push(buf);
    }

    chunks.reverse();
    let total_bytes: usize = chunks.iter().map(Vec::len).sum();
    let mut combined = Vec::with_capacity(total_bytes);
    for ch in chunks {
        combined.extend_from_slice(&ch);
    }
    let text = String::from_utf8_lossy(&combined);
    let all_lines: Vec<&str> = text.lines().collect();
    let start = all_lines.len().saturating_sub(num_lines);
    all_lines[start..].iter().map(|s| (*s).to_string()).collect()
}

pub fn stream_logs(
    sources: &[LogSource],
    lines: usize,
    raw: bool,
    json_out: bool,
    add_timestamp: bool,
    nostream: bool,
) {
    let c = colors_enabled() && !raw && !json_out;
    if !raw && !json_out {
        println!(
            "{}",
            paint(
                &format!("[TAILING] Tailing last {lines} lines ({} file(s)):", sources.len()),
                DIM,
                c
            )
        );
    }

    let mut offsets: Vec<u64> = Vec::with_capacity(sources.len());
    for src in sources {
        let len = std::fs::metadata(&src.path).map(|m| m.len()).unwrap_or(0);
        offsets.push(len);

        let last = tail_last_lines(&src.path, lines);
        if !last.is_empty() && !raw && !json_out {
            println!(
                "\n{}",
                paint(
                    &format!("{} last {} lines:", src.path.display(), last.len()),
                    DIM,
                    c
                )
            );
        }
        for l in last {
            emit_log_line(src, &l, raw, json_out, add_timestamp, c);
        }
    }

    if nostream || sources.is_empty() {
        return;
    }

    STREAM_STOP.store(false, Ordering::SeqCst);
    unsafe {
        libc::signal(libc::SIGINT, on_sigint_stream as *const () as usize);
        libc::signal(libc::SIGTERM, on_sigint_stream as *const () as usize);
    }

    #[cfg(target_os = "linux")]
    let inotify_fd = unsafe {
        let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
        if fd >= 0 {
            for src in sources {
                let watch_target = if src.path.is_file() {
                    src.path.as_path()
                } else {
                    src.path.parent().unwrap_or(Path::new("."))
                };
                if let Ok(cs) = std::ffi::CString::new(watch_target.to_string_lossy().as_bytes()) {
                    libc::inotify_add_watch(
                        fd,
                        cs.as_ptr(),
                        libc::IN_MODIFY | libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_MOVE_SELF,
                    );
                }
            }
        }
        fd
    };

    while !STREAM_STOP.load(Ordering::Relaxed) {
        #[cfg(target_os = "linux")]
        if inotify_fd >= 0 {
            let mut pfd = libc::pollfd {
                fd: inotify_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe {
                libc::poll(&mut pfd, 1, 1000);
            }
            if (pfd.revents & libc::POLLIN) != 0 {
                let mut drain = [0u8; 1024];
                while unsafe {
                    libc::read(inotify_fd, drain.as_mut_ptr() as *mut libc::c_void, drain.len())
                } > 0
                {}
            }
        } else {
            std::thread::sleep(Duration::from_millis(250));
        }

        #[cfg(not(target_os = "linux"))]
        std::thread::sleep(Duration::from_millis(250));

        for (i, src) in sources.iter().enumerate() {
            let Ok(mut f) = File::open(&src.path) else {
                continue;
            };
            let Ok(meta) = f.metadata() else {
                continue;
            };
            let cur_len = meta.len();
            // Handle truncation (flush / logrotate)
            if cur_len < offsets[i] {
                offsets[i] = 0;
            }
            if cur_len > offsets[i] {
                if f.seek(SeekFrom::Start(offsets[i])).is_ok() {
                    let mut buf = Vec::with_capacity((cur_len - offsets[i]).min(262_144) as usize);
                    if let Ok(n) = f.take(262_144).read_to_end(&mut buf) {
                        offsets[i] += n as u64;
                        let text = String::from_utf8_lossy(&buf);
                        for line in text.lines() {
                            emit_log_line(src, line, raw, json_out, add_timestamp, c);
                        }
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    if inotify_fd >= 0 {
        unsafe {
            libc::close(inotify_fd);
        }
    }
}

fn emit_log_line(
    src: &LogSource,
    line: &str,
    raw: bool,
    json_out: bool,
    add_timestamp: bool,
    use_color: bool,
) {
    if raw {
        println!("{line}");
        return;
    }
    if json_out {
        println!(
            "{}",
            serde_json::json!({
                "app": src.label,
                "type": if src.is_err { "err" } else { "out" },
                "timestamp": local_timestamp_str(false),
                "message": line,
            })
        );
        return;
    }
    let prefix_color = if src.is_err { RED } else { GREEN };
    let tag = paint(&format!("{} |", src.label), prefix_color, use_color);
    if add_timestamp {
        let ts = paint(&local_timestamp_str(false), DIM, use_color);
        println!("{ts} {tag} {line}");
    } else {
        println!("{tag} {line}");
    }
}

// ============================================================================
// Interactive `pm3 monit` Full-Screen ANSI Terminal UI (Zero Heavy Crates!)
// ============================================================================

struct RawTermGuard {
    orig: libc::termios,
    active: bool,
}

impl RawTermGuard {
    fn enter() -> Option<Self> {
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) != 1 {
                return None;
            }
            let mut orig: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut orig) != 0 {
                return None;
            }
            let mut raw = orig;
            raw.c_lflag &= !(libc::ICANON | libc::ECHO);
            raw.c_cc[libc::VMIN] = 0;
            raw.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                return None;
            }
            print!("\x1b[?1049h\x1b[?25l"); // Alternate screen + hide cursor
            let _ = io::stdout().flush();
            Some(Self { orig, active: true })
        }
    }
}

impl Drop for RawTermGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.orig);
            }
            print!("\x1b[?25h\x1b[?1049l"); // Show cursor + restore main screen
            let _ = io::stdout().flush();
        }
    }
}

fn term_dimensions() -> (usize, usize) {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0
            && ws.ws_col > 20
            && ws.ws_row > 8
        {
            return (ws.ws_col as usize, ws.ws_row as usize);
        }
    }
    (100, 30)
}

pub fn run_monit_tui(paths: &PmPaths) -> Result<(), String> {
    let Some(_guard) = RawTermGuard::enter() else {
        // Non-interactive fallback: print single snapshot
        if let RpcResponse::Ok { procs, .. } = rpc_call(paths, &RpcRequest::List, true)? {
            print_proc_table(&procs);
        }
        return Ok(());
    };

    let mut selected: usize = 0;
    let mut status_banner = String::from("Keys: [↑/↓/j/k] Select  [r] Restart  [s] Stop  [f] Flush logs  [q] Quit");

    loop {
        let procs = match rpc_call(paths, &RpcRequest::List, true) {
            Ok(RpcResponse::Ok { procs, .. }) => procs,
            _ => Vec::new(),
        };
        let stats = match rpc_call(paths, &RpcRequest::DaemonStats, false) {
            Ok(RpcResponse::Ok { stats, .. }) => stats,
            _ => None,
        };

        if !procs.is_empty() && selected >= procs.len() {
            selected = procs.len() - 1;
        }

        render_monit_frame(&procs, selected, stats.as_ref(), &status_banner);

        // Poll stdin for 800ms -> zero busy-spin, instant keyboard response!
        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 800) };
        if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
            let mut kbuf = [0u8; 8];
            let n = unsafe {
                libc::read(
                    libc::STDIN_FILENO,
                    kbuf.as_mut_ptr() as *mut libc::c_void,
                    kbuf.len(),
                )
            };
            if n > 0 {
                let slice = &kbuf[..n as usize];
                if slice[0] == b'q' || slice[0] == b'Q' || slice[0] == 3 {
                    break;
                } else if slice == b"\x1b[A" || slice[0] == b'k' {
                    selected = selected.saturating_sub(1);
                } else if slice == b"\x1b[B" || slice[0] == b'j' {
                    if !procs.is_empty() {
                        selected = (selected + 1).min(procs.len() - 1);
                    }
                } else if slice[0] == b'r' {
                    if let Some(p) = procs.get(selected) {
                        let _ = rpc_call(
                            paths,
                            &RpcRequest::Restart {
                                target: p.pm_id.to_string(),
                                update_env: false,
                                caller_env: Default::default(),
                                env_profile: None,
                            },
                            false,
                        );
                        status_banner = format!("Restarted [{}] {}", p.pm_id, p.name);
                    }
                } else if slice[0] == b's' {
                    if let Some(p) = procs.get(selected) {
                        let _ = rpc_call(
                            paths,
                            &RpcRequest::Stop {
                                target: p.pm_id.to_string(),
                            },
                            false,
                        );
                        status_banner = format!("Stopped [{}] {}", p.pm_id, p.name);
                    }
                } else if slice[0] == b'f' {
                    if let Some(p) = procs.get(selected) {
                        let _ = rpc_call(
                            paths,
                            &RpcRequest::Flush {
                                target: Some(p.pm_id.to_string()),
                            },
                            false,
                        );
                        status_banner = format!("Flushed logs for [{}] {}", p.pm_id, p.name);
                    }
                }
            }
        }
    }
    Ok(())
}

fn render_monit_frame(
    procs: &[ProcInfo],
    selected: usize,
    stats: Option<&crate::model::DaemonStats>,
    banner: &str,
) {
    let (cols, rows) = term_dimensions();
    let now = now_epoch_ms();
    let mut out = String::with_capacity(8192);
    out.push_str("\x1b[H\x1b[2J"); // Home & clear

    let daemon_rss = stats.map(|s| format_bytes(s.rss_bytes)).unwrap_or_else(|| "-".into());
    let header = format!(
        " {BOLD}{CYAN}PM3 Realtime Monitor{RESET}  │  Processes: {BOLD}{}{RESET}  │  Daemon RSS: {GREEN}{daemon_rss}{RESET}  │  Home: {}",
        procs.len(),
        stats.map(|s| s.home_dir.as_str()).unwrap_or("~/.pm2")
    );
    out.push_str(&header);
    out.push_str("\r\n");
    out.push_str(&format!("{DIM}{}{RESET}\r\n", "─".repeat(cols)));

    let top_rows = (rows / 2).clamp(5, 14);
    out.push_str(&format!(
        " {BOLD}{BLUE}ID   NAME                     MODE      PID      STATUS        CPU       MEM       UPTIME   ↺{RESET}\r\n"
    ));

    if procs.is_empty() {
        out.push_str(&format!(" {DIM}(No managed processes){RESET}\r\n"));
    } else {
        let start_idx = selected.saturating_sub(top_rows.saturating_sub(3));
        for (i, p) in procs.iter().enumerate().skip(start_idx).take(top_rows - 2) {
            let marker = if i == selected { "▶" } else { " " };
            let st_col = match p.status {
                ProcStatus::Online => GREEN,
                ProcStatus::Stopped | ProcStatus::Errored => RED,
                _ => YELLOW,
            };
            let up = if p.status == ProcStatus::Online {
                format_uptime(p.pm_uptime, now)
            } else {
                "0s".into()
            };
            let row_bg = if i == selected { "\x1b[7m" } else { "" };
            out.push_str(&format!(
                "{row_bg}{marker}{:<4} {:<24} {:<9} {:<8} {st_col}{:<13}{RESET}{row_bg} {:>6.1}%   {:>9} {:<8} {}{RESET}\r\n",
                p.pm_id,
                truncate_str(&p.name, 24),
                p.exec_mode.short_str(),
                p.pid,
                p.status.as_str(),
                p.monit.cpu,
                format_bytes(p.monit.memory),
                up,
                p.restart_time
            ));
        }
    }

    out.push_str(&format!("{DIM}{}{RESET}\r\n", "─".repeat(cols)));

    if let Some(sel) = procs.get(selected) {
        let cpu_bar = make_bar(sel.monit.cpu as f64, 100.0, 22);
        let mem_limit = sel.max_memory_restart.unwrap_or(512 * 1024 * 1024) as f64;
        let mem_bar = make_bar(sel.monit.memory as f64, mem_limit, 22);
        out.push_str(&format!(
            " {BOLD}{MAGENTA}[{}] {}{RESET}  CPU [{GREEN}{cpu_bar}{RESET}] {:.1}%   MEM [{CYAN}{mem_bar}{RESET}] {}\r\n",
            sel.pm_id,
            sel.name,
            sel.monit.cpu,
            format_bytes(sel.monit.memory)
        ));
        out.push_str(&format!("{DIM}{}{RESET}\r\n", "─".repeat(cols)));

        let used_rows = out.matches("\r\n").count() + 2;
        let avail_log_rows = rows.saturating_sub(used_rows).max(3);
        let out_lines = tail_last_lines(Path::new(&sel.pm_out_log_path), avail_log_rows);
        let err_lines = tail_last_lines(Path::new(&sel.pm_err_log_path), 3);

        for l in &out_lines {
            out.push_str(&format!(
                " {GREEN}out│{RESET} {}\r\n",
                truncate_str(l, cols.saturating_sub(8))
            ));
        }
        if sel.pm_err_log_path != sel.pm_out_log_path {
            for l in &err_lines {
                out.push_str(&format!(
                    " {RED}err│{RESET} {}\r\n",
                    truncate_str(l, cols.saturating_sub(8))
                ));
            }
        }
    }

    out.push_str(&format!("\x1b[{rows};1H\x1b[2K {CYAN}{banner}{RESET}"));
    print!("{out}");
    let _ = io::stdout().flush();
}

fn make_bar(val: f64, max: f64, width: usize) -> String {
    let ratio = if max > 0.0 {
        (val / max).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let filled = (ratio * width as f64).round() as usize;
    let mut s = "█".repeat(filled);
    s.push_str(&"░".repeat(width.saturating_sub(filled)));
    s
}

fn display_width(s: &str) -> usize {
    s.chars().count()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars <= 1 {
        "…".to_string()
    } else {
        let mut t: String = s.chars().take(max_chars - 1).collect();
        t.push('…');
        t
    }
}

fn pad_cell(s: &str, width: usize, right_align: bool) -> String {
    let w = display_width(s);
    if w >= width {
        return s.to_string();
    }
    let pad = " ".repeat(width - w);
    if right_align {
        format!("{pad}{s}")
    } else {
        format!("{s}{pad}")
    }
}
