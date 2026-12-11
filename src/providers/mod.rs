// Unified Provider registry, Win32 process snapshot helper, and Snapshot model.

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod openchamber;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{DateTime, Local};
use regex::Regex;
use windows::Win32::Foundation::{CloseHandle, FILETIME, MAX_PATH};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::config::Config;
use crate::jsonl::JsonlStatsCache;

pub const APP_ORDER: &[&str] = &["claude", "codex", "antigravity", "openchamber"];

#[derive(Clone, Debug, Default)]
pub struct SessionInfo {
    pub name: String,
    pub cwd: String,
    pub busy: bool,
    pub waiting: bool,
    pub waiting_for: String,
    pub session_id: String,
    pub host: String,
    /// Local sessions only: the process, "interactive" or not, and its start (ms since 1970)
    pub pid: u32,
    pub kind: String,
    pub started_ms: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct ProviderSnapshot {
    pub id: String,
    pub short: String,
    pub title: String,
    pub enabled: bool,
    pub active: bool,
    pub busy: u32,
    pub waiting: u32,
    pub model_badge: String,
    pub is_estimate: bool,
    pub pct: i32,
    pub pct_5h: Option<i32>,
    pub pct_week: Option<i32>,
    pub pct2: Option<i32>,
    pub reset_at: Option<DateTime<Local>>,
    pub display_num: String,
    pub display_unit: String,
    pub main_color: String,
    pub pill_color: String,
    pub reset_line: String,
    pub row1_lbl: String,
    pub row1_val: String,
    pub row1_pct: i32,
    pub row1_color: String,
    pub row2_lbl: String,
    pub row2_val: String,
    pub row2_pct: i32,
    pub row2_color: String,
    pub sessions_txt: String,
    pub sessions_list: Vec<SessionInfo>,
    pub status_page: String,
    pub status_txt: String,
    pub day_line1: String,
    pub day_line2: String,
    pub spark_colors: Vec<String>,
}

impl ProviderSnapshot {
    pub fn disabled(id: &str, short: &str, title: &str, pill_color: &str) -> Self {
        Self {
            id: id.to_string(),
            short: short.to_string(),
            title: title.to_string(),
            enabled: false,
            active: false,
            busy: 0,
            waiting: 0,
            model_badge: "DISABLED".to_string(),
            is_estimate: true,
            pct: 0,
            pct_5h: None,
            pct_week: None,
            pct2: None,
            reset_at: None,
            display_num: "--".to_string(),
            display_unit: "%".to_string(),
            main_color: "#FF71717A".to_string(),
            pill_color: pill_color.to_string(),
            reset_line: String::new(),
            row1_lbl: String::new(),
            row1_val: String::new(),
            row1_pct: 0,
            row1_color: "#FF71717A".to_string(),
            row2_lbl: String::new(),
            row2_val: String::new(),
            row2_pct: 0,
            row2_color: "#FF71717A".to_string(),
            sessions_txt: String::new(),
            sessions_list: Vec::new(),
            status_page: String::new(),
            status_txt: String::new(),
            day_line1: String::new(),
            day_line2: String::new(),
            spark_colors: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProcEntry {
    pub pid: u32,
    pub exe_name: String,
    pub full_path: Option<String>,
    pub start_filetime: Option<i64>,
}

pub fn snapshot_processes() -> Vec<ProcEntry> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe_name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                let pid = entry.th32ProcessID;
                let mut full_path = None;
                let mut start_filetime = None;

                // Only query full path / start time for relevant process names or on demand
                let lower = exe_name.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "claude.exe" | "codex.exe" | "antigravity.exe" | "agy.exe" | "openchamber.exe" | "opencode.exe"
                ) {
                    if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                        let mut buf = [0u16; MAX_PATH as usize * 4];
                        let mut sz = buf.len() as u32;
                        if QueryFullProcessImageNameW(
                            h,
                            PROCESS_NAME_WIN32,
                            windows::core::PWSTR(buf.as_mut_ptr()),
                            &mut sz,
                        )
                        .is_ok()
                        {
                            full_path = Some(String::from_utf16_lossy(&buf[..sz as usize]));
                        }
                        let (mut ct, mut et, mut kt, mut ut) = (
                            FILETIME::default(),
                            FILETIME::default(),
                            FILETIME::default(),
                            FILETIME::default(),
                        );
                        if GetProcessTimes(h, &mut ct, &mut et, &mut kt, &mut ut).is_ok() {
                            let ft = ((ct.dwHighDateTime as i64) << 32) | (ct.dwLowDateTime as i64);
                            start_filetime = Some(ft);
                        }
                        let _ = CloseHandle(h);
                    }
                }

                out.push(ProcEntry {
                    pid,
                    exe_name,
                    full_path,
                    start_filetime,
                });

                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Full path of a process's exe, when this user may query it.
pub fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; MAX_PATH as usize * 4];
        let mut sz = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut sz).is_ok();
        let _ = CloseHandle(h);
        if ok {
            Some(String::from_utf16_lossy(&buf[..sz as usize]))
        } else {
            None
        }
    }
}

pub fn process_start_filetime(pid: u32) -> Option<i64> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut ct, mut et, mut kt, mut ut) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let ok = GetProcessTimes(h, &mut ct, &mut et, &mut kt, &mut ut).is_ok();
        let _ = CloseHandle(h);
        if ok {
            Some(((ct.dwHighDateTime as i64) << 32) | (ct.dwLowDateTime as i64))
        } else {
            None
        }
    }
}

pub enum ProbeResult {
    Done { stdout: Vec<u8>, stderr: Vec<u8> },
    TimedOut,
    SpawnFailed(std::io::Error),
}

/// Runs a background CLI probe with stdout and stderr piped. Both are read while it
/// runs, so a chatty CLI cannot fill a pipe and stall; past `timeout` the whole
/// process tree is ended (a `.cmd` shim's node child included), so a probe never
/// stays stuck. `on_start` gets the pid as soon as the process exists.
pub fn run_cli_probe(cmd: &mut std::process::Command, timeout: std::time::Duration, on_start: impl FnOnce(u32)) -> ProbeResult {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Instant;

    let mut child = match cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return ProbeResult::SpawnFailed(e),
    };
    on_start(child.id());
    let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
    for (is_out, pipe) in [
        (true, child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>)),
        (false, child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)),
    ] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut b);
            }
            let _ = tx.send((is_out, b));
        });
    }
    drop(tx);

    let start = Instant::now();
    let kill_tree = |pid: u32| {
        let _ = std::process::Command::new("taskkill.exe")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
    };
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) if start.elapsed() > timeout => {
                kill_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return ProbeResult::TimedOut;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(120)),
        }
    }
    // Exited: collect what it wrote. A grandchild still holding a pipe open must not
    // keep us here, so wait only for what is left of the timeout (at least 5 s).
    let deadline = Instant::now() + timeout.saturating_sub(start.elapsed()).max(std::time::Duration::from_secs(5));
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    for _ in 0..2 {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((true, b)) => stdout = b,
            Ok((false, b)) => stderr = b,
            Err(_) => break,
        }
    }
    ProbeResult::Done { stdout, stderr }
}

pub fn find_exe_on_path(stem: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exts = ["exe", "cmd", "bat"];
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let cand = dir.join(format!("{}.{}", stem, ext));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn walk_jsonl_files(root: &Path, out: &mut Vec<(PathBuf, std::time::SystemTime)>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            walk_jsonl_files(&path, out);
        } else if ft.is_file() && path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
            if let Ok(meta) = entry.metadata() {
                if let Ok(mtime) = meta.modified() {
                    out.push((path, mtime));
                }
            }
        }
    }
}

pub fn format_model_short_name(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return "AUTO".to_string();
    }
    static RX_CL1: OnceLock<Regex> = OnceLock::new();
    static RX_CL2: OnceLock<Regex> = OnceLock::new();
    static RX_GEM: OnceLock<Regex> = OnceLock::new();
    static RX_PAR: OnceLock<Regex> = OnceLock::new();
    static RX_SUF: OnceLock<Regex> = OnceLock::new();

    let rx_cl1 = RX_CL1.get_or_init(|| Regex::new(r"(?i)claude-([a-z]+)-(\d+)-(\d+)").unwrap());
    if let Some(c) = rx_cl1.captures(s) {
        return format!("{} {}.{}", &c[1], &c[2], &c[3]).to_uppercase();
    }
    let rx_cl2 = RX_CL2.get_or_init(|| Regex::new(r"(?i)claude-([a-z]+)-(\d+)").unwrap());
    if let Some(c) = rx_cl2.captures(s) {
        return format!("{} {}", &c[1], &c[2]).to_uppercase();
    }
    let rx_gem = RX_GEM.get_or_init(|| Regex::new(r"(?i)gemini[-_\s]*([\d.]+)?[-_\s]*([a-z0-9]+)").unwrap());
    if let Some(c) = rx_gem.captures(s) {
        let ver = c.get(1).map(|m| format!("{} ", m.as_str())).unwrap_or_default();
        return format!("GEMINI {}{}", ver, &c[2]).trim().to_uppercase();
    }
    let rx_par = RX_PAR.get_or_init(|| Regex::new(r"\s*\([^)]*\)\s*").unwrap());
    let rx_suf = RX_SUF.get_or_init(|| Regex::new(r"(?i)-(medium|high|low|minimal|latest|\d{8})$").unwrap());
    let cleaned = rx_par.replace_all(s, "");
    let cleaned = rx_suf.replace_all(&cleaned, "");
    let mut trimmed = cleaned.trim_matches(&['-', '_', ' '][..]).to_string();
    if trimmed.chars().count() > 16 {
        trimmed = trimmed.chars().take(16).collect::<String>();
        trimmed = trimmed.trim_matches(&['-', '_', ' '][..]).to_string();
    }
    trimmed.to_uppercase()
}

pub struct ProvidersManager {
    pub jsonl_cache: JsonlStatsCache,
    pub claude: claude::ClaudeProvider,
    pub codex: codex::CodexProvider,
    pub antigravity: antigravity::AntigravityProvider,
    pub openchamber: openchamber::OpenChamberProvider,
    pub snapshots: Vec<ProviderSnapshot>,
}

impl ProvidersManager {
    pub fn new(smoke: bool) -> Self {
        Self {
            jsonl_cache: JsonlStatsCache::default(),
            claude: claude::ClaudeProvider::new(smoke),
            codex: codex::CodexProvider::new(),
            antigravity: antigravity::AntigravityProvider::new(smoke),
            openchamber: openchamber::OpenChamberProvider::new(),
            snapshots: Vec::new(),
        }
    }

    pub fn update_all(&mut self, cfg: &Config, remote_sessions: &[SessionInfo]) {
        let procs = snapshot_processes();
        let mut out = Vec::with_capacity(4);

        // 1. Claude
        if !cfg.app("claude").enabled {
            out.push(ProviderSnapshot::disabled("claude", "CL", "CLAUDE USAGE", "#FFD77757"));
        } else {
            out.push(self.claude.collect(cfg, &procs, &mut self.jsonl_cache, remote_sessions));
        }

        // 2. Codex
        if !cfg.app("codex").enabled {
            out.push(ProviderSnapshot::disabled("codex", "CX", "CODEX USAGE", "#FF34D399"));
        } else {
            out.push(self.codex.collect(cfg, &procs, &mut self.jsonl_cache));
        }

        // 3. Antigravity
        if !cfg.app("antigravity").enabled {
            out.push(ProviderSnapshot::disabled("antigravity", "AG", "ANTIGRAVITY", "#FFA78BFA"));
        } else {
            out.push(self.antigravity.collect(cfg, &procs, &mut self.jsonl_cache));
        }

        // 4. OpenChamber
        if !cfg.app("openchamber").enabled {
            out.push(ProviderSnapshot::disabled("openchamber", "OC", "OPENCHAMBER", "#FFF59E0B"));
        } else {
            out.push(self.openchamber.collect(cfg, &procs));
        }

        self.snapshots = out;
    }

    pub fn get(&self, app_id: &str) -> Option<&ProviderSnapshot> {
        self.snapshots.iter().find(|s| s.id == app_id)
    }

    pub fn active_snapshots(&self) -> Vec<&ProviderSnapshot> {
        self.snapshots.iter().filter(|s| s.enabled && s.active).collect()
    }

    pub fn idle_snapshots(&self) -> Vec<&ProviderSnapshot> {
        self.snapshots.iter().filter(|s| s.enabled && !s.active).collect()
    }
}
