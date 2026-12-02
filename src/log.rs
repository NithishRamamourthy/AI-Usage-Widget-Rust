use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

const LOG_MAX_BYTES: u64 = 256 * 1024;
const LOG_KEEP_LINES: usize = 500;

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn init_log_path(root: &Path) {
    let p = if let Ok(env_p) = std::env::var("AIW_LOG_FILE") {
        if !env_p.trim().is_empty() {
            PathBuf::from(env_p)
        } else {
            root.join("widget-error.log")
        }
    } else {
        root.join("widget-error.log")
    };
    let _ = LOG_PATH.set(p);
}

pub fn write_log(kind: &str, message: &str) {
    let Some(path) = LOG_PATH.get() else {
        return;
    };
    write_log_to(path, kind, message);
}

pub fn write_widget_log(kind: &str, message: &str) {
    write_log(kind, message);
}

pub fn write_log_to(path: &Path, kind: &str, message: &str) {
    let ts = Local::now().format("%Y-%m-%dT%H:%M:%S");
    let line = format!("{ts}\t{kind}: {message}\n");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > LOG_MAX_BYTES {
            if let Ok(content) = fs::read_to_string(path) {
                let lines: Vec<&str> = content.lines().collect();
                let start = lines.len().saturating_sub(LOG_KEEP_LINES);
                let trimmed = lines[start..].join("\n") + "\n";
                let _ = fs::write(path, trimmed);
            }
        }
    }
}

fn is_pid_alive(pid: u32) -> bool {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let _ = CloseHandle(h);
            true
        } else {
            false
        }
    }
}

/// Cleans stale temp probe files whose owner PID is no longer alive.
pub fn clear_stale_temp_files() {
    let own_pid = std::process::id();
    let tmp = std::env::temp_dir();
    let Ok(entries) = fs::read_dir(&tmp) else {
        return;
    };
    let rx = regex::Regex::new(
        r"^aiw-(?:claude-usage|claude-auth|claude-ver|antigravity-usage|antigravity-cli|openchamber)-(\d+)\.(?:txt|err|json|log)$",
    )
    .unwrap();
    let smoke_rx = regex::Regex::new(r"^aiw-smoke-(\d+)$").unwrap();

    for entry in entries.flatten() {
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        if let Some(caps) = rx.captures(&name) {
            if let Ok(pid) = caps[1].parse::<u32>() {
                if pid != own_pid && !is_pid_alive(pid) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        } else if let Some(caps) = smoke_rx.captures(&name) {
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    let old_enough = meta
                        .modified()
                        .ok()
                        .and_then(|m| m.elapsed().ok())
                        .map(|d| d.as_secs() > 86_400)
                        .unwrap_or(false);
                    if old_enough {
                        if let Ok(pid) = caps[1].parse::<u32>() {
                            if !is_pid_alive(pid) {
                                let _ = fs::remove_dir_all(entry.path());
                            }
                        }
                    }
                }
            }
        }
    }
}
