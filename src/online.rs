// Background Online Probes:
//   - Remote Claude sessions (HTTP or local file path)
//   - Service status (Statuspage summary.json for status.claude.com & status.openai.com)
//   - Claude account (`claude auth status`)
//   - Claude Code version (`claude --version` vs downloads.claude.ai + CHANGELOG.md)
//   - Widget GitHub release check & self-updater

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use regex::Regex;

use crate::config::{user_home_dir, Config};
use crate::i18n::{tr, tr_fmt};
use crate::providers::{find_exe_on_path, SessionInfo};
use crate::theme::{parse_hex_or, Color};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const CLAUDE_CHANGELOG_PAGE: &str = "https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md";

#[derive(Clone, Debug)]
pub struct ServiceStatus {
    pub indicator: String,
    pub description: String,
    pub incidents: Vec<String>,
    pub broken: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct FormattedService {
    pub text: String,
    pub color: Color,
    pub tip: String,
}

#[derive(Clone, Debug)]
pub struct AccountInfo {
    pub logged_in: bool,
    pub plan: String,
    pub email: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct WidgetRelease {
    pub ver: String,
    pub url: String,
    pub notes: Vec<String>,
    pub setup_url: Option<String>,
    /// Portable Rust build attached to the release (`ai-usage-widget*.exe`); this edition
    /// updates by swapping its own exe, since the setup installs the PowerShell edition.
    pub exe_url: Option<String>,
}

/// Progress of a widget self-update started from the card's version line.
#[derive(Clone, Debug, PartialEq)]
pub enum WidgetUpdateState {
    Idle,
    Downloading(String),
    Failed(String, String),
    Ready(String, PathBuf),
}

/// True for a release asset that is this edition's portable exe (not the PowerShell setup).
pub fn is_rust_exe_asset(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".exe") && n.starts_with("ai-usage-widget") && !n.contains("setup")
}

/// Minimal check that a downloaded file is a Windows executable worth swapping in.
pub fn looks_like_exe(bytes: &[u8]) -> bool {
    bytes.len() > 100 * 1024 && bytes.starts_with(b"MZ")
}

/// Swap the running exe for `new_exe`: Windows lets a running exe be renamed, so the
/// current one becomes `<name>.exe.old` (removed on the next start) and the new one takes
/// its place. Returns the path to launch.
pub fn swap_in_new_exe(current: &Path, new_exe: &Path) -> Result<PathBuf, String> {
    let old = current.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(current, &old).map_err(|e| format!("rename: {}", e))?;
    if let Err(e) = std::fs::copy(new_exe, current) {
        let _ = std::fs::rename(&old, current); // put the working exe back
        return Err(format!("copy: {}", e));
    }
    let _ = std::fs::remove_file(new_exe);
    Ok(current.to_path_buf())
}

/// Records in `update-state.json` that the user was told about `ver`; true only the first
/// time, so the notification shows once per version, even across restarts.
pub fn mark_release_notified(root: &Path, ver: &str) -> bool {
    let path = root.join("update-state.json");
    let mut state: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&path)
        .ok()
        .map(|t| t.trim_start_matches('\u{feff}').to_string())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if state.get("notified").and_then(|v| v.as_str()) == Some(ver) {
        return false;
    }
    state.insert("notified".into(), serde_json::Value::String(ver.to_string()));
    let _ = std::fs::write(&path, serde_json::to_string_pretty(&state).unwrap_or_default());
    true
}

/// Remove the previous exe left behind by an update.
pub fn remove_old_exe_after_update() {
    if let Ok(cur) = std::env::current_exe() {
        let _ = std::fs::remove_file(cur.with_extension("exe.old"));
    }
}

pub fn parse_status_summary(json_str: &str) -> Option<ServiceStatus> {
    let j: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let indicator = j
        .pointer("/status/indicator")
        .and_then(|v| v.as_str())
        .unwrap_or("none")
        .to_string();
    let description = j
        .pointer("/status/description")
        .and_then(|v| v.as_str())
        .unwrap_or("All systems operational")
        .to_string();
    let incidents = j
        .get("incidents")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|i| i.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    static RX_PAREN: OnceLock<Regex> = OnceLock::new();
    let rx_paren = RX_PAREN.get_or_init(|| Regex::new(r"\s*\(.*\)\s*$").unwrap());

    let mut broken = Vec::new();
    if let Some(comps) = j.get("components").and_then(|v| v.as_array()) {
        for c in comps {
            if c.get("group").and_then(|g| g.as_bool()) == Some(true) {
                continue;
            }
            let st = c.get("status").and_then(|s| s.as_str()).unwrap_or("operational");
            if st == "operational" {
                continue;
            }
            let raw_name = c.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let clean_name = rx_paren.replace(raw_name, "").to_string();
            broken.push((clean_name, st.to_string()));
        }
    }

    Some(ServiceStatus {
        indicator,
        description,
        incidents,
        broken,
    })
}

pub fn format_service_status(st: Option<&ServiceStatus>, page: &str, lang: &str) -> FormattedService {
    let Some(st) = st else {
        return FormattedService {
            text: tr(lang, "Checking service status...").to_string(),
            color: Color::rgb(0x71, 0x71, 0x7A),
            tip: page.to_string(),
        };
    };
    let color = match st.indicator.as_str() {
        "none" => parse_hex_or("#FF4ADE80", Color::rgb(0x4A, 0xDE, 0x80)),
        "minor" => parse_hex_or("#FFFBBF24", Color::rgb(0xFB, 0xBF, 0x24)),
        "maintenance" => parse_hex_or("#FF60A5FA", Color::rgb(0x60, 0xA5, 0xFA)),
        _ => parse_hex_or("#FFF87171", Color::rgb(0xF8, 0x71, 0x71)),
    };
    let text = if st.indicator == "none" {
        tr(lang, &st.description).to_string()
    } else if let Some(inc) = st.incidents.first() {
        inc.clone()
    } else if !st.broken.is_empty() {
        let names: Vec<&str> = st.broken.iter().map(|(n, _)| n.as_str()).collect();
        tr_fmt(lang, "Degraded: {0}", &[&names.join(", ")])
    } else {
        st.description.clone()
    };

    let mut tip = vec![st.description.clone()];
    for i in &st.incidents {
        tip.push(format!("• {}", i));
    }
    for (n, s) in &st.broken {
        tip.push(format!("{}: {}", n, s.replace('_', " ")));
    }
    tip.push(String::new());
    tip.push(tr_fmt(lang, "Click to open {0}", &[page]));
    FormattedService {
        text,
        color,
        tip: tip.join("\n"),
    }
}

pub fn format_session_list(list: &[SessionInfo], lang: &str) -> String {
    if list.is_empty() {
        return tr(lang, "No Claude Code sessions running").to_string();
    }
    let mut sorted = list.to_vec();
    sorted.sort_by(|a, b| {
        let rank = |s: &SessionInfo| if s.waiting { 0 } else if s.busy { 1 } else { 2 };
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });
    let mut lines = Vec::new();
    for s in sorted {
        let mark = if s.waiting {
            "?"
        } else if s.busy {
            "\u{25B6}"
        } else {
            "\u{25CB}"
        };
        let mut line = format!("{}  {}", mark, s.name);
        if s.waiting && !s.waiting_for.is_empty() {
            line.push_str(&format!("  ({})", tr_fmt(lang, "waiting: {0}", &[&s.waiting_for])));
        }
        let mut where_parts = Vec::new();
        if !s.cwd.is_empty() {
            where_parts.push(s.cwd);
        }
        if !s.host.is_empty() {
            where_parts.push(format!("@ {}", s.host));
        }
        if !where_parts.is_empty() {
            line.push_str(&format!("\n     {}", where_parts.join("  ")));
        }
        lines.push(line);
    }
    format!(
        "\u{25B6} {}   ?  {}   \u{25CB} {}\n\n{}",
        tr(lang, "working"),
        tr(lang, "waiting for you"),
        tr(lang, "idle"),
        lines.join("\n")
    )
}

pub fn parse_remote_sessions(text: &str) -> Vec<SessionInfo> {
    let Ok(j) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    if let Some(gen_at) = j.get("generatedAt").and_then(|v| v.as_str()) {
        if let Ok(dt) = DateTime::parse_from_rfc3339(gen_at) {
            let age = (Utc::now() - dt.with_timezone(&Utc)).num_seconds();
            if age > 120 {
                return Vec::new();
            }
        }
    }
    let host_name = j.get("host").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let arr_opt = j
        .get("sessions")
        .and_then(|v| v.as_array())
        .or_else(|| j.as_array());
    let Some(arr) = arr_opt else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for s in arr {
        if !s.is_object() {
            continue;
        }
        let cwd = s.get("cwd").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let sid = s.get("sessionId").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mut name = s.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if name.is_empty() && !cwd.is_empty() {
            name = Path::new(&cwd)
                .file_name()
                .and_then(|x| x.to_str())
                .unwrap_or(&cwd)
                .to_string();
        }
        if name.is_empty() && !sid.is_empty() {
            name = sid.chars().take(8).collect();
        }
        let status = s.get("status").and_then(|v| v.as_str()).unwrap_or("");
        out.push(SessionInfo {
            name,
            cwd,
            busy: status == "busy",
            waiting: status == "waiting",
            waiting_for: s.get("waitingFor").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            session_id: sid,
            host: host_name.clone(),
            ..Default::default()
        });
    }
    out
}

pub fn parse_auth_status(json_str: &str) -> Option<AccountInfo> {
    let j: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let logged_in = j.get("loggedIn").and_then(|v| v.as_bool()).unwrap_or(false);
    let raw_plan = j.get("subscriptionType").and_then(|v| v.as_str()).unwrap_or("");
    let plan = match raw_plan {
        "max" => "Max".to_string(),
        "pro" => "Pro".to_string(),
        "team" => "Team".to_string(),
        "enterprise" => "Enterprise".to_string(),
        "free" => "Free".to_string(),
        "" => {
            let am = j.get("authMethod").and_then(|v| v.as_str()).unwrap_or("");
            if !am.is_empty() && am != "claude.ai" {
                "API".to_string()
            } else {
                String::new()
            }
        }
        other => other.to_string(),
    };
    let email = j.get("email").and_then(|v| v.as_str()).unwrap_or("").to_string();
    Some(AccountInfo { logged_in, plan, email })
}

pub fn parse_semver_tuple(ver: &str) -> Option<(u32, u32, u32)> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| Regex::new(r"(\d+)\.(\d+)\.(\d+)").unwrap());
    let c = rx.captures(ver)?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver_tuple(latest), parse_semver_tuple(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn parse_changelog_items(text: &str, from: &str, to: &str) -> Vec<String> {
    let (Some(v_from), Some(v_to)) = (parse_semver_tuple(from), parse_semver_tuple(to)) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for chunk in text.split("\n## ") {
        let header = chunk.lines().next().unwrap_or("");
        let Some(ver) = parse_semver_tuple(header) else {
            continue;
        };
        if ver <= v_from || ver > v_to {
            continue;
        }
        for line in chunk.lines().skip(1) {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                items.push(rest.replace('`', ""));
            }
        }
    }
    items
}

pub fn parse_release_json(json_str: &str) -> Option<WidgetRelease> {
    let j: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let tag = j.get("tag_name").and_then(|v| v.as_str())?;
    let (maj, min, pat) = parse_semver_tuple(tag)?;
    let ver = format!("{}.{}.{}", maj, min, pat);
    let url = j.get("html_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let body = j.get("body").and_then(|v| v.as_str()).unwrap_or("");
    let mut notes = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            notes.push(format!("• {}", rest.replace("**", "").replace('`', "")));
        }
    }
    let setup_url = j
        .get("assets")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|a| {
                let name = a.get("name")?.as_str()?;
                if name.contains("Setup") && name.ends_with(".exe") {
                    a.get("browser_download_url")?.as_str().map(|s| s.to_string())
                } else {
                    None
                }
            })
        });

    let exe_url = j
        .get("assets")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|a| {
                let name = a.get("name")?.as_str()?;
                if is_rust_exe_asset(name) {
                    a.get("browser_download_url")?.as_str().map(|s| s.to_string())
                } else {
                    None
                }
            })
        });

    Some(WidgetRelease {
        ver,
        url,
        notes,
        setup_url,
        exe_url,
    })
}

#[derive(Default)]
struct SharedOnline {
    statuses: HashMap<String, (ServiceStatus, Instant)>,
    status_busy: HashMap<String, bool>,
    account: Option<AccountInfo>,
    account_try: Option<Instant>,
    account_busy: bool,
    claude_local_ver: Option<String>,
    claude_local_try: Option<Instant>,
    claude_local_busy: bool,
    claude_latest_ver: Option<String>,
    claude_latest_try: Option<Instant>,
    claude_latest_busy: bool,
    claude_changelog: Option<String>,
    claude_changelog_try: Option<Instant>,
    claude_changelog_busy: bool,
    widget_release: Option<WidgetRelease>,
    widget_release_try: Option<Instant>,
    widget_release_busy: bool,
    widget_update: Option<WidgetUpdateState>,
    remote_cache: HashMap<String, (Vec<SessionInfo>, Instant, bool)>,
}

pub struct OnlineManager {
    pub enabled: bool,
    pub root_dir: PathBuf,
    claude_exe: Option<PathBuf>,
    shared: Arc<Mutex<SharedOnline>>,
}

impl OnlineManager {
    pub fn new(enabled: bool, root_dir: PathBuf) -> Self {
        Self {
            enabled,
            root_dir,
            claude_exe: find_exe_on_path("claude"),
            shared: Arc::new(Mutex::new(SharedOnline::default())),
        }
    }

    pub fn poll_all(&self, cfg: &Config, focused_status_page: &str) {
        self.poll_remote_sessions(cfg);
        if !self.enabled {
            return;
        }
        if cfg.show_status && !focused_status_page.is_empty() {
            self.poll_status_page(focused_status_page, cfg.status_interval_seconds.max(30.0));
        }
        if cfg.show_account {
            self.poll_account(cfg.account_interval_seconds.max(60.0));
        }
        self.poll_claude_versions(cfg.version_interval_seconds.max(300.0));
        if cfg.check_widget_updates && !cfg.rust_update_repo.is_empty() {
            self.poll_widget_release(&cfg.rust_update_repo, cfg.version_interval_seconds.max(600.0));
        }
    }

    fn poll_remote_sessions(&self, cfg: &Config) {
        let every = Duration::from_secs(cfg.refresh_seconds.max(4) - 1);
        for src in cfg.remote_sessions.iter().filter(|s| !s.trim().is_empty()) {
            let src_key = src.clone();
            let is_http = src.starts_with("http://") || src.starts_with("https://");
            if is_http && !self.enabled {
                continue;
            }
            let should_run = if let Ok(mut g) = self.shared.lock() {
                match g.remote_cache.get(&src_key) {
                    Some((_, last, busy)) if *busy || last.elapsed() < every => false,
                    Some((_, _, busy)) => {
                        let _ = busy;
                        if let Some(e) = g.remote_cache.get_mut(&src_key) {
                            e.2 = true;
                        }
                        true
                    }
                    None => {
                        g.remote_cache.insert(src_key.clone(), (Vec::new(), Instant::now(), true));
                        true
                    }
                }
            } else {
                false
            };

            if should_run {
                let shared = Arc::clone(&self.shared);
                thread::spawn(move || {
                    let text_opt = if is_http {
                        ureq::AgentBuilder::new()
                            .timeout(Duration::from_secs(6))
                            .user_agent("AI-Usage-Widget")
                            .build()
                            .get(&src_key)
                            .call()
                            .ok()
                            .and_then(|r| r.into_string().ok())
                    } else {
                        std::fs::read_to_string(&src_key).ok()
                    };
                    let parsed = text_opt.as_deref().map(parse_remote_sessions).unwrap_or_default();
                    if let Ok(mut g) = shared.lock() {
                        g.remote_cache.insert(src_key, (parsed, Instant::now(), false));
                    }
                });
            }
        }
    }

    pub fn remote_sessions(&self) -> Vec<SessionInfo> {
        let Ok(g) = self.shared.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (list, at, _) in g.remote_cache.values() {
            if at.elapsed() <= Duration::from_secs(120) {
                out.extend(list.iter().cloned());
            }
        }
        out
    }

    fn poll_status_page(&self, page: &str, every_sec: f64) {
        let should_run = if let Ok(mut g) = self.shared.lock() {
            if g.status_busy.get(page).copied().unwrap_or(false) {
                false
            } else if let Some((_, at)) = g.statuses.get(page) {
                if at.elapsed() < Duration::from_secs_f64(every_sec) {
                    false
                } else {
                    g.status_busy.insert(page.to_string(), true);
                    true
                }
            } else {
                g.status_busy.insert(page.to_string(), true);
                true
            }
        } else {
            false
        };

        if should_run {
            let page_key = page.to_string();
            let url = format!("{}/api/v2/summary.json", page.trim_end_matches('/'));
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let parsed = ureq::AgentBuilder::new()
                    .timeout(Duration::from_secs(8))
                    .user_agent("AI-Usage-Widget")
                    .build()
                    .get(&url)
                    .call()
                    .ok()
                    .and_then(|r| r.into_string().ok())
                    .and_then(|t| parse_status_summary(&t));
                if let Ok(mut g) = shared.lock() {
                    if let Some(st) = parsed {
                        g.statuses.insert(page_key.clone(), (st, Instant::now()));
                    }
                    g.status_busy.insert(page_key, false);
                }
            });
        }
    }

    pub fn service_status(&self, page: &str) -> Option<ServiceStatus> {
        self.shared
            .lock()
            .ok()
            .and_then(|g| g.statuses.get(page).map(|(s, _)| s.clone()))
    }

    fn poll_account(&self, every_sec: f64) {
        let Some(ref exe) = self.claude_exe else { return };
        let should_run = if let Ok(mut g) = self.shared.lock() {
            if g.account_busy {
                false
            } else if let Some(prev) = g.account_try {
                if prev.elapsed() < Duration::from_secs_f64(every_sec) {
                    false
                } else {
                    g.account_busy = true;
                    g.account_try = Some(Instant::now());
                    true
                }
            } else {
                g.account_busy = true;
                g.account_try = Some(Instant::now());
                true
            }
        } else {
            false
        };

        if should_run {
            let exe_path = exe.clone();
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let out = Command::new(&exe_path)
                    .args(["auth", "status"])
                    .current_dir(std::env::temp_dir())
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                    .ok();
                if let Ok(mut g) = shared.lock() {
                    if let Some(o) = out {
                        let s = String::from_utf8_lossy(&o.stdout);
                        if let Some(acc) = parse_auth_status(&s) {
                            g.account = Some(acc);
                        }
                    }
                    g.account_busy = false;
                }
            });
        }
    }

    pub fn account(&self) -> Option<AccountInfo> {
        self.shared.lock().ok().and_then(|g| g.account.clone())
    }

    fn poll_claude_versions(&self, every_sec: f64) {
        if let Some(ref exe) = self.claude_exe {
            let run_local = if let Ok(mut g) = self.shared.lock() {
                if !g.claude_local_busy
                    && g.claude_local_try
                        .map(|t| t.elapsed() >= Duration::from_secs(600))
                        .unwrap_or(true)
                {
                    g.claude_local_busy = true;
                    g.claude_local_try = Some(Instant::now());
                    true
                } else {
                    false
                }
            } else {
                false
            };

            if run_local {
                let exe_path = exe.clone();
                let shared = Arc::clone(&self.shared);
                thread::spawn(move || {
                    let out = Command::new(&exe_path)
                        .arg("--version")
                        .current_dir(std::env::temp_dir())
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .creation_flags(CREATE_NO_WINDOW)
                        .output()
                        .ok();
                    if let Ok(mut g) = shared.lock() {
                        if let Some(o) = out {
                            let s = String::from_utf8_lossy(&o.stdout);
                            if let Some((maj, min, pat)) = parse_semver_tuple(&s) {
                                g.claude_local_ver = Some(format!("{}.{}.{}", maj, min, pat));
                            }
                        }
                        g.claude_local_busy = false;
                    }
                });
            }
        }

        let run_latest = if let Ok(mut g) = self.shared.lock() {
            if !g.claude_latest_busy
                && g.claude_latest_try
                    .map(|t| t.elapsed() >= Duration::from_secs_f64(every_sec))
                    .unwrap_or(true)
            {
                g.claude_latest_busy = true;
                g.claude_latest_try = Some(Instant::now());
                true
            } else {
                false
            }
        } else {
            false
        };

        if run_latest {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let channel = read_claude_update_channel();
                let url = format!("https://downloads.claude.ai/claude-code-releases/{}", channel);
                let latest = ureq::AgentBuilder::new()
                    .timeout(Duration::from_secs(8))
                    .user_agent("AI-Usage-Widget")
                    .build()
                    .get(&url)
                    .call()
                    .ok()
                    .and_then(|r| r.into_string().ok())
                    .and_then(|t| parse_semver_tuple(&t))
                    .map(|(a, b, c)| format!("{}.{}.{}", a, b, c));
                if let Ok(mut g) = shared.lock() {
                    if let Some(v) = latest {
                        g.claude_latest_ver = Some(v);
                    }
                    g.claude_latest_busy = false;
                }
            });
        }

        // If an update is waiting, also fetch CHANGELOG.md once per hour
        let need_chg = if let Ok(mut g) = self.shared.lock() {
            let newer = match (&g.claude_latest_ver, &g.claude_local_ver) {
                (Some(lat), Some(loc)) => is_newer_version(lat, loc),
                _ => false,
            };
            if newer
                && !g.claude_changelog_busy
                && g.claude_changelog_try
                    .map(|t| t.elapsed() >= Duration::from_secs(3600))
                    .unwrap_or(true)
            {
                g.claude_changelog_busy = true;
                g.claude_changelog_try = Some(Instant::now());
                true
            } else {
                false
            }
        } else {
            false
        };

        if need_chg {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let txt = ureq::AgentBuilder::new()
                    .timeout(Duration::from_secs(10))
                    .user_agent("AI-Usage-Widget")
                    .build()
                    .get("https://raw.githubusercontent.com/anthropics/claude-code/main/CHANGELOG.md")
                    .call()
                    .ok()
                    .and_then(|r| r.into_string().ok());
                if let Ok(mut g) = shared.lock() {
                    if let Some(t) = txt {
                        g.claude_changelog = Some(t);
                    }
                    g.claude_changelog_busy = false;
                }
            });
        }
    }

    pub fn claude_versions(&self) -> (bool, Option<String>, Option<String>, Option<Vec<String>>) {
        let has_exe = self.claude_exe.is_some();
        let Ok(g) = self.shared.lock() else {
            return (has_exe, None, None, None);
        };
        let items = match (&g.claude_changelog, &g.claude_local_ver, &g.claude_latest_ver) {
            (Some(chg), Some(loc), Some(lat)) if is_newer_version(lat, loc) => {
                Some(parse_changelog_items(chg, loc, lat))
            }
            _ => None,
        };
        (
            has_exe,
            g.claude_local_ver.clone(),
            g.claude_latest_ver.clone(),
            items,
        )
    }

    pub fn start_claude_update(&self) {
        let Some(ref exe) = self.claude_exe else { return };
        let cmd_line = format!("\"{}\" update & pause", exe.display());
        let _ = Command::new("cmd.exe").args(["/c", &cmd_line]).spawn();
        if let Ok(mut g) = self.shared.lock() {
            g.claude_local_try = None;
        }
    }

    fn poll_widget_release(&self, repo: &str, every_sec: f64) {
        let should_run = if let Ok(mut g) = self.shared.lock() {
            if !g.widget_release_busy
                && g.widget_release_try
                    .map(|t| t.elapsed() >= Duration::from_secs_f64(every_sec))
                    .unwrap_or(true)
            {
                g.widget_release_busy = true;
                g.widget_release_try = Some(Instant::now());
                true
            } else {
                false
            }
        } else {
            false
        };

        if should_run {
            let url = format!("https://api.github.com/repos/{}/releases/latest", repo);
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let rel = ureq::AgentBuilder::new()
                    .timeout(Duration::from_secs(10))
                    .user_agent("AI-Usage-Widget")
                    .build()
                    .get(&url)
                    .set("Cache-Control", "no-cache")
                    .call()
                    .ok()
                    .and_then(|r| r.into_string().ok())
                    .and_then(|t| parse_release_json(&t));
                if let Ok(mut g) = shared.lock() {
                    if let Some(r) = rel {
                        g.widget_release = Some(r);
                    }
                    g.widget_release_busy = false;
                }
            });
        }
    }

    pub fn widget_release(&self) -> Option<WidgetRelease> {
        self.shared.lock().ok().and_then(|g| g.widget_release.clone())
    }

    pub fn is_git_copy(&self) -> bool {
        self.root_dir.join(".git").exists()
    }

    pub fn widget_update_state(&self) -> WidgetUpdateState {
        self.shared
            .lock()
            .ok()
            .and_then(|g| g.widget_update.clone())
            .unwrap_or(WidgetUpdateState::Idle)
    }

    /// Clicked "update": download the release's portable exe in the background. A git
    /// copy, or a release without this edition's exe, opens the release page instead.
    /// Returns false when it opened the page.
    pub fn start_widget_update(&self, rel: &WidgetRelease) -> bool {
        let Some(url) = rel.exe_url.clone().filter(|_| !self.is_git_copy()) else {
            crate::win32::open_url_or_path(&rel.url);
            return false;
        };
        let ver = rel.ver.clone();
        if let Ok(mut g) = self.shared.lock() {
            if matches!(g.widget_update, Some(WidgetUpdateState::Downloading(_)) | Some(WidgetUpdateState::Ready(..))) {
                return true;
            }
            g.widget_update = Some(WidgetUpdateState::Downloading(ver.clone()));
        }
        let shared = Arc::clone(&self.shared);
        thread::spawn(move || {
            let dest = std::env::temp_dir().join(format!("ai-usage-widget-{}.exe", ver));
            let result = (|| -> Result<PathBuf, String> {
                let resp = ureq::AgentBuilder::new()
                    .timeout(Duration::from_secs(120))
                    .user_agent("AI-Usage-Widget")
                    .build()
                    .get(&url)
                    .call()
                    .map_err(|e| e.to_string())?;
                use std::io::Read;
                let mut bytes = Vec::new();
                resp.into_reader()
                    .take(64 * 1024 * 1024)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if !looks_like_exe(&bytes) {
                    return Err("download failed".into());
                }
                std::fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
                Ok(dest)
            })();
            if let Ok(mut g) = shared.lock() {
                g.widget_update = Some(match result {
                    Ok(p) => WidgetUpdateState::Ready(ver, p),
                    Err(e) => {
                        crate::log::write_widget_log("update", &e);
                        WidgetUpdateState::Failed(ver, e)
                    }
                });
            }
        });
        true
    }

    /// Takes a finished download (once), for the main loop to swap in and restart.
    pub fn take_ready_update(&self) -> Option<PathBuf> {
        let mut g = self.shared.lock().ok()?;
        if let Some(WidgetUpdateState::Ready(_, p)) = g.widget_update.clone() {
            g.widget_update = Some(WidgetUpdateState::Idle);
            return Some(p);
        }
        None
    }
}

fn read_claude_update_channel() -> String {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| user_home_dir().join(".claude"));
    if let Ok(txt) = std::fs::read_to_string(dir.join("settings.json")) {
        if let Ok(j) = serde_json::from_str::<serde_json::Value>(&txt) {
            if let Some(ch) = j.get("autoUpdatesChannel").and_then(|v| v.as_str()) {
                if ch == "stable" || ch == "latest" {
                    return ch.to_string();
                }
            }
        }
    }
    "latest".to_string()
}
