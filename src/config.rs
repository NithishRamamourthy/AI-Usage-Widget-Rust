use crate::i18n::{tr, tr_fmt};
use crate::log::write_log_to;
use chrono::Local;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const WIDGET_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_classic")]
    pub skin: String,
    #[serde(default = "default_auto")]
    pub scene: String,
    #[serde(default = "default_session")]
    pub main_metric: String,
    #[serde(default = "default_token_target")]
    pub daily_token_target: i64,
    #[serde(default = "default_budget_usd")]
    pub daily_budget_usd: f64,
}

fn default_true() -> bool {
    true
}
fn default_classic() -> String {
    "classic".to_string()
}
fn default_auto() -> String {
    "auto".to_string()
}
fn default_session() -> String {
    "session".to_string()
}
fn default_token_target() -> i64 {
    12_000_000
}
fn default_budget_usd() -> f64 {
    15.0
}

impl AppConfig {
    pub fn default_for(id: &str) -> Self {
        match id {
            "codex" => Self {
                enabled: true,
                skin: "classic".into(),
                scene: "auto".into(),
                main_metric: "session".into(),
                daily_token_target: 8_000_000,
                daily_budget_usd: 15.0,
            },
            "antigravity" => Self {
                enabled: true,
                skin: "classic".into(),
                scene: "auto".into(),
                main_metric: "session".into(),
                daily_token_target: 35_000_000,
                daily_budget_usd: 15.0,
            },
            "openchamber" => Self {
                enabled: true,
                skin: "classic".into(),
                scene: "auto".into(),
                main_metric: "budget".into(),
                daily_token_target: 12_000_000,
                daily_budget_usd: 15.0,
            },
            _ => Self {
                enabled: true,
                skin: "classic".into(),
                scene: "auto".into(),
                main_metric: "session".into(),
                daily_token_target: 12_000_000,
                daily_budget_usd: 15.0,
            },
        }
    }
}

fn deser_opt_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<Value>::deserialize(deserializer)?;
    Ok(match opt {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s,
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub refresh_seconds: u64,
    pub claude_usage_interval_seconds: u64,
    pub antigravity_usage_interval_seconds: u64,
    pub active_cooldown_minutes: f64,
    pub idle_behavior: String,
    pub show_pill: bool,
    pub pill_style: String,
    #[serde(rename = "pillOnAutoHide", alias = "pillAutoHide")]
    pub pill_auto_hide: String,
    #[serde(rename = "hideFlyoutOnOutsideClick", alias = "autoHideFlyout")]
    pub auto_hide_flyout: bool,
    pub pill_show_weekly: bool,
    pub mascots_rest_when_idle: bool,
    #[serde(deserialize_with = "deser_opt_string")]
    pub accent: String,
    pub tray_reset_clock: bool,
    pub show_mascot: bool,
    pub show_sky: bool,
    pub show_sessions: bool,
    pub show_stats: bool,
    pub language: String,
    pub show_advisor: bool,
    pub advisor_interval_minutes: u64,
    pub advisor_disk_gb: u64,
    pub advisor_junk_gb: u64,
    pub advisor_unused_days: u64,
    pub advisor_uptime_days: u64,
    pub advisor_mem_percent: u64,
    pub show_chat: bool,
    pub chat_model: String,
    pub chat_timeout_seconds: u64,
    pub chat_compact: bool,
    pub chat_auto_run: bool,
    pub chat_bypass: bool,
    pub quick_model: String,
    pub show_reminders: bool,
    pub show_tasks: bool,
    pub show_actions: bool,
    pub show_lists: bool,
    pub tasks_max_percent: u32,
    pub jobs_no_admin: bool,
    #[serde(deserialize_with = "deser_opt_string")]
    pub clawd_home: String,
    pub clawd_session: bool,
    pub clawd_session_name: String,
    pub clawd_session_admin: bool,
    pub clawd_session_hidden: bool,
    pub sky_mode: String,
    pub weather_interval_seconds: f64,
    #[serde(deserialize_with = "deser_opt_string")]
    pub weather_lat: String,
    #[serde(deserialize_with = "deser_opt_string")]
    pub weather_lon: String,
    pub show_history: bool,
    pub show_status: bool,
    pub status_interval_seconds: f64,
    pub show_account: bool,
    pub account_interval_seconds: f64,
    pub version_interval_seconds: f64,
    pub check_widget_updates: bool,
    pub update_repo: String,
    /// Where this (Rust) edition looks for its own releases; `updateRepo` is the PowerShell edition's
    pub rust_update_repo: String,
    pub remote_sessions: Vec<String>,
    pub pet_order: String,
    pub notify_on_limits: bool,
    pub show_flyout_on_start: bool,
    pub expanded: bool,
    #[serde(rename = "scale", alias = "windowScale")]
    pub window_scale: f64,
    pub pill_scale: f64,
    pub opacity: f64,
    pub topmost: bool,
    pub warn_percent: f64,
    pub crit_percent: f64,
    pub theme: String,
    pub pill_left: Option<f64>,
    pub pill_top: Option<f64>,
    pub flyout_left: Option<f64>,
    pub flyout_top: Option<f64>,
    pub apps: IndexMap<String, AppConfig>,
    #[serde(flatten)]
    pub extra: IndexMap<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        let mut apps = IndexMap::new();
        for id in ["claude", "codex", "antigravity", "openchamber"] {
            apps.insert(id.to_string(), AppConfig::default_for(id));
        }
        Self {
            refresh_seconds: 8,
            claude_usage_interval_seconds: 90,
            antigravity_usage_interval_seconds: 120,
            active_cooldown_minutes: 10.0,
            idle_behavior: "dot".into(),
            show_pill: true,
            pill_style: "terrarium".into(),
            pill_auto_hide: "follow".into(),
            auto_hide_flyout: true,
            pill_show_weekly: false,
            mascots_rest_when_idle: true,
            accent: String::new(),
            tray_reset_clock: false,
            show_mascot: true,
            show_sky: true,
            show_sessions: true,
            show_stats: true,
            language: "en".into(),
            show_advisor: true,
            advisor_interval_minutes: 30,
            advisor_disk_gb: 10,
            advisor_junk_gb: 5,
            advisor_unused_days: 90,
            advisor_uptime_days: 7,
            advisor_mem_percent: 40,
            show_chat: true,
            chat_model: "sonnet".into(),
            chat_timeout_seconds: 300,
            chat_compact: true,
            chat_auto_run: false,
            chat_bypass: false,
            quick_model: "haiku".into(),
            show_reminders: true,
            show_tasks: true,
            show_actions: true,
            show_lists: true,
            tasks_max_percent: 80,
            jobs_no_admin: true,
            clawd_home: String::new(),
            clawd_session: false,
            clawd_session_name: "ai-usage-widget".into(),
            clawd_session_admin: false,
            clawd_session_hidden: true,
            sky_mode: "real".into(),
            weather_interval_seconds: 900.0,
            weather_lat: String::new(),
            weather_lon: String::new(),
            show_history: true,
            show_status: true,
            status_interval_seconds: 120.0,
            show_account: true,
            account_interval_seconds: 600.0,
            version_interval_seconds: 3600.0,
            check_widget_updates: true,
            update_repo: "NithishRamamourthy/AI-Usage-Widget".into(),
            rust_update_repo: "NithishRamamourthy/AI-Usage-Widget-Rust".into(),
            remote_sessions: Vec::new(),
            pet_order: "cycle".into(),
            notify_on_limits: true,
            show_flyout_on_start: true,
            expanded: false,
            window_scale: 1.0,
            pill_scale: 1.0,
            opacity: 0.98,
            topmost: true,
            warn_percent: 65.0,
            crit_percent: 85.0,
            theme: "auto".into(),
            pill_left: None,
            pill_top: None,
            flyout_left: None,
            flyout_top: None,
            apps,
            extra: IndexMap::new(),
        }
    }
}

impl Config {
    pub fn app(&self, id: &str) -> AppConfig {
        self.apps
            .get(id)
            .cloned()
            .unwrap_or_else(|| AppConfig::default_for(id))
    }

    pub fn app_mut(&mut self, id: &str) -> &mut AppConfig {
        self.apps
            .entry(id.to_string())
            .or_insert_with(|| AppConfig::default_for(id))
    }

    pub fn clawd_home_opt(&self) -> Option<PathBuf> {
        let s = self.clawd_home.trim();
        if s.is_empty() {
            let def = user_home_dir().join("Clawd");
            if def.is_dir() {
                Some(def)
            } else {
                None
            }
        } else {
            Some(PathBuf::from(expand_env_vars(s)))
        }
    }
}

pub struct ConfigStore {
    pub path: PathBuf,
    last_mtime: Option<SystemTime>,
}

impl ConfigStore {
    pub fn resolve_path(root: &Path) -> PathBuf {
        std::env::var("AIW_CONFIG_FILE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("config.json"))
    }

    pub fn load(path: PathBuf) -> (Self, Config) {
        let mut store = Self {
            path,
            last_mtime: None,
        };
        let cfg = store.read_now();
        (store, cfg)
    }

    fn read_now(&mut self) -> Config {
        if !self.path.exists() {
            return Config::default();
        }
        self.last_mtime = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return Config::default();
        };
        let raw_trimmed = raw.trim_start_matches('\u{feff}');
        match serde_json::from_str::<Config>(raw_trimmed) {
            Ok(mut parsed) => {
                for id in ["claude", "codex", "antigravity", "openchamber"] {
                    parsed
                        .apps
                        .entry(id.to_string())
                        .or_insert_with(|| AppConfig::default_for(id));
                }
                if let Some(Value::Bool(b)) = parsed.extra.get("pillShowSecondLimit") {
                    if !raw_trimmed.contains("pillShowWeekly") {
                        parsed.pill_show_weekly = *b;
                    }
                }
                parsed
            }
            Err(e) => {
                let stamp = Local::now().format("%Y%m%d-%H%M%S");
                let bad_name = format!(
                    "{}.bad-{stamp}",
                    self.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                );
                let bad_path = self.path.with_file_name(&bad_name);
                let _ = fs::copy(&self.path, &bad_path);
                let log_p = self
                    .path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join("widget-error.log");
                write_log_to(
                    &log_p,
                    "config",
                    &format!("config.json is not valid JSON ({e}); using defaults, original kept as {bad_name}"),
                );
                Config::default()
            }
        }
    }

    pub fn save(&mut self, cfg: &Config) {
        let tmp = PathBuf::from(format!("{}.tmp", self.path.display()));
        let log_p = self
            .path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("widget-error.log");
        match serde_json::to_string_pretty(cfg) {
            Ok(json) => {
                if let Err(e) = fs::write(&tmp, json.as_bytes()) {
                    write_log_to(&log_p, "config", &format!("could not write config temp: {e}"));
                    let _ = fs::remove_file(&tmp);
                    return;
                }
                if let Err(e) = atomic_replace(&tmp, &self.path) {
                    write_log_to(&log_p, "config", &format!("could not replace config.json: {e}"));
                    let _ = fs::remove_file(&tmp);
                    return;
                }
                self.last_mtime = fs::metadata(&self.path).and_then(|m| m.modified()).ok();
            }
            Err(e) => {
                write_log_to(&log_p, "config", &format!("serialize error: {e}"));
            }
        }
    }

    pub fn reload_if_changed(&mut self) -> Option<Config> {
        let meta = fs::metadata(&self.path).ok()?;
        let mtime = meta.modified().ok()?;
        let changed = match self.last_mtime {
            Some(prev) => mtime
                .duration_since(prev)
                .map(|d| d.as_millis() > 200)
                .unwrap_or(false),
            None => true,
        };
        if changed {
            Some(self.read_now())
        } else {
            None
        }
    }
}

pub fn atomic_replace(tmp: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACE_FILE_FLAGS};
        if dst.exists() {
            let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
            let tmp_w: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
            let ok = unsafe {
                ReplaceFileW(
                    PCWSTR(dst_w.as_ptr()),
                    PCWSTR(tmp_w.as_ptr()),
                    PCWSTR::null(),
                    REPLACE_FILE_FLAGS(0),
                    None,
                    None,
                )
            };
            if ok.is_ok() {
                return Ok(());
            }
        }
    }
    fs::rename(tmp, dst)
}

pub fn user_home_dir() -> PathBuf {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

pub fn expand_env_vars(s: &str) -> String {
    let mut out = s.to_string();
    for (k, v) in std::env::vars() {
        let pat = format!("%{k}%");
        if out.to_ascii_lowercase().contains(&pat.to_ascii_lowercase()) {
            let rx = regex::RegexBuilder::new(&regex::escape(&pat))
                .case_insensitive(true)
                .build()
                .unwrap();
            out = rx.replace_all(&out, v.as_str()).into_owned();
        }
    }
    out
}

pub fn resolve_widget_root() -> PathBuf {
    if let Ok(custom) = std::env::var("AIW_ROOT_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(Path::to_path_buf);
        for _ in 0..5 {
            let Some(dir) = cur else { break };
            if dir.join("skins").is_dir() {
                return dir;
            }
            cur = dir.parent().map(Path::to_path_buf);
        }
        if let Some(dir) = exe.parent() {
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn format_compact_tokens(n: i64) -> String {
    let n = n.max(0);
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.0}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn format_reset_span(target: chrono::DateTime<Local>, lang: &str) -> String {
    let span = target.signed_duration_since(Local::now());
    if span.num_seconds() <= 0 {
        return tr(lang, "resetting soon").to_string();
    }
    let days = span.num_days();
    let hours = span.num_hours() % 24;
    let mins = span.num_minutes() % 60;
    if days >= 1 {
        tr_fmt(lang, "{0}d {1}h", &[&days.to_string(), &hours.to_string()])
    } else if span.num_hours() >= 1 {
        tr_fmt(
            lang,
            "{0}h {1}m",
            &[&span.num_hours().to_string(), &mins.to_string()],
        )
    } else {
        let m = ((span.num_seconds() as f64) / 60.0).ceil().max(1.0) as i64;
        tr_fmt(lang, "{0}m", &[&m.to_string()])
    }
}
