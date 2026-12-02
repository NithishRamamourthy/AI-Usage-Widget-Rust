// Clawd Side Panel (`%USERPROFILE%\Clawd`):
//   - Chat with Clawd (headless `claude -p` in Clawd's home)
//   - Reminders (`reminders\YYYY-MM\YYYY-MM-DD HH-mm Title.md` + due popup/snooze)
//   - Recurring Tasks (`tasks\<name>.md` with `every:` / `at:`)
//   - One-Click Actions (`actions\<name>.md` with `kind: command|clawd`)
//   - Markdown Checklists (`lists\<name>.md` with `- [ ]` / `- [x]`)
//   - PC Health Tips (`tips.md` + read-only disk/temp/uptime advisor scan)

use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, NaiveDateTime, TimeZone};
use regex::Regex;

use crate::card_ui::PanelBadgeInfo;
use crate::config::{user_home_dir, Config};
use crate::i18n::tr;
use crate::render::{Canvas, FontWeightKind, RectF, TextAlign};
use crate::theme::Color;
use crate::win32::open_url_or_path;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const PANEL_DIP_W: f32 = 388.0;
pub const PANEL_DIP_H: f32 = 476.0;

#[derive(Clone, Debug)]
pub struct ReminderItem {
    pub path: PathBuf,
    pub at: DateTime<Local>,
    pub text: String,
    pub repeat: String,
}

#[derive(Clone, Debug)]
pub struct ListItem {
    pub line_idx: usize,
    pub done: bool,
    pub text: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct ActionItem {
    pub name: String,
    pub path: PathBuf,
    pub kind: String,
    pub text: String,
}

#[derive(Default)]
struct SharedPanelBg {
    scan: Option<crate::advisor::ScanResult>,
    scan_busy: bool,
    last_pc_scan: Option<Instant>,
    action_status: String,
}

pub struct ClawdPanel {
    pub open: bool,
    pub smoke: bool,
    pub tab: &'static str,
    pub scroll_y: f32,
    pub max_scroll: f32,
    pub input_focused: bool,
    pub input_buf: String,
    pub stick_to_bottom: bool,
    pub selected_list: String,
    pub due_reminders: Vec<ReminderItem>,
    fired_paths: HashSet<PathBuf>,
    shared: Arc<Mutex<SharedPanelBg>>,
    adv_state: crate::advisor::AdvisorState,
    adv_state_path: PathBuf,
    adv_scan_seen: Option<DateTime<Local>>, // last scan already taken in
    adv_prev_cpu: Vec<String>,
    adv_seen_sigs: HashSet<String>,
    tips: Vec<crate::advisor::Tip>,
    pub engine: crate::clawd::Engine,
    session: crate::clawd_session::ClawdSessionKeeper,
    pub feed: crate::clawd_session::PhoneFeed,
    /// Live local Claude Code sessions, as the Claude provider read them this refresh
    pub sessions: Vec<crate::providers::SessionInfo>,
    /// The plan's usage now (higher of session and week), for tasks to wait on
    pub usage_pct: Option<u32>,
    task_msg: String,
}

impl ClawdPanel {
    pub fn new(smoke: bool) -> Self {
        Self {
            open: false,
            smoke,
            tab: "chat",
            scroll_y: 0.0,
            max_scroll: 0.0,
            input_focused: true,
            input_buf: String::new(),
            stick_to_bottom: true,
            selected_list: "Shopping".to_string(),
            due_reminders: Vec::new(),
            fired_paths: HashSet::new(),
            shared: Arc::new(Mutex::new(SharedPanelBg::default())),
            adv_state_path: if smoke {
                std::env::temp_dir().join(format!("aiw-advisor-{}.json", std::process::id()))
            } else {
                crate::config::resolve_widget_root().join("advisor-state.json")
            },
            adv_state: crate::advisor::AdvisorState::default(),
            adv_scan_seen: None,
            adv_prev_cpu: Vec::new(),
            adv_seen_sigs: HashSet::new(),
            tips: Vec::new(),
            engine: crate::clawd::Engine::new(&crate::config::resolve_widget_root(), smoke),
            session: crate::clawd_session::ClawdSessionKeeper::new(&crate::config::resolve_widget_root()),
            feed: crate::clawd_session::PhoneFeed::default(),
            sessions: Vec::new(),
            usage_pct: None,
            task_msg: String::new(),
        }
    }

    pub fn clawd_home(&self, cfg: &Config) -> PathBuf {
        if self.smoke {
            return std::env::temp_dir().join(format!("aiw-clawd-{}", std::process::id()));
        }
        let raw = cfg.clawd_home.trim();
        let p = if raw.is_empty() {
            user_home_dir().join("Clawd")
        } else {
            PathBuf::from(raw)
        };
        let _ = std::fs::create_dir_all(&p);
        p
    }

    pub fn scroll(&mut self, delta_y: f32) {
        self.scroll_y = (self.scroll_y - delta_y).clamp(0.0, self.max_scroll.max(0.0));
    }

    /// Periodic tick: checks due reminders and runs local read-only PC tips scan if enabled.
    /// Returns any newly fired reminder titles so the caller can hop Clawd / notify.
    pub fn tick(&mut self, cfg: &Config) -> Vec<String> {
        let mut newly_fired = Vec::new();
        if cfg.show_reminders {
            let home = self.clawd_home(cfg);
            let now = Local::now();
            for r in load_reminders(&home, &self.fired_paths) {
                if r.at <= now {
                    self.fired_paths.insert(r.path.clone());
                    archive_due_reminder(&home, &r, now);
                    newly_fired.push(r.text.clone());
                    let mut r = r;
                    if let Some(f) = r.path.file_name() {
                        r.path = home.join("reminders").join("done").join(r.at.format("%Y-%m").to_string()).join(f);
                    }
                    self.due_reminders.push(r);
                }
            }
        }
        if cfg.show_advisor && !self.smoke {
            let every = Duration::from_secs(cfg.advisor_interval_minutes.max(5) * 60);
            let need_scan = self
                .shared
                .lock()
                .ok()
                .map(|g| !g.scan_busy && g.last_pc_scan.map(|t| t.elapsed() >= every).unwrap_or(true))
                .unwrap_or(false);
            if need_scan {
                self.scan_pc_now(cfg);
            }
        }
        self.take_in_scan(cfg);
        if !self.smoke {
            let home = self.clawd_home(cfg);
            let sessions = std::mem::take(&mut self.sessions);
            self.session.tick(cfg, &home, &sessions);
            self.sessions = sessions;
            // The phone conversation, shown in the chat and given to Claude as context
            let id = self.session.session_id();
            if cfg.clawd_session && !id.is_empty() {
                let since = self.engine.chat.since;
                if self.feed.update(&crate::clawd_session::transcript_path(&home, &id), since) {
                    self.stick_to_bottom = true;
                }
            }
        }
        newly_fired
    }

    /// Starts a look over the computer on a background thread (a few seconds plus a
    /// 10-second CPU sample).
    pub fn scan_pc_now(&mut self, cfg: &Config) {
        let shared = Arc::clone(&self.shared);
        if let Ok(mut g) = shared.lock() {
            if g.scan_busy {
                return;
            }
            g.scan_busy = true;
            g.last_pc_scan = Some(Instant::now());
        }
        if self.adv_scan_seen.is_none() {
            self.adv_state = crate::advisor::load_state(&self.adv_state_path);
        }
        let opt = crate::advisor::ScanOptions {
            disk_gb: cfg.advisor_disk_gb as f64,
            unused_days: cfg.advisor_unused_days as f64,
            app_min_mb: 100.0,
            mem_percent: cfg.advisor_mem_percent as f64,
            cpu_percent: 80.0,
            cpu_sample: Duration::from_secs(if self.smoke { 1 } else { 10 }),
        };
        thread::spawn(move || {
            let r = crate::advisor::scan(&opt);
            if let Ok(mut g) = shared.lock() {
                g.scan = Some(r);
                g.scan_busy = false;
            }
        });
    }

    /// Picks up chat replies, finished scripts and task runs; `run_tasks` also starts due tasks.
    pub fn poll_engine(&mut self, cfg: &Config, run_tasks: bool) -> crate::clawd::EngineEvents {
        let home = self.clawd_home(cfg);
        let tips = self.tips.clone();
                let remote = self.feed.items.clone();
        let usage = self.usage_pct;
        self.engine.poll(cfg, &home, &crate::clawd::ContextInputs { tips: &tips, remote: &remote }, usage, run_tasks && !self.smoke)
    }

    pub fn scan_busy(&self) -> bool {
        self.shared.lock().map(|g| g.scan_busy).unwrap_or(false)
    }

    /// A finished scan: a CPU hog must be busy in two scans in a row; the first scan's
    /// autostart list is the baseline (only new entries are news).
    fn take_in_scan(&mut self, cfg: &Config) {
        let fresh = {
            let Ok(mut g) = self.shared.lock() else { return };
            match g.scan.as_mut() {
                Some(s) if s.at != self.adv_scan_seen => {
                    let now_cpu: Vec<String> = s.cpu.iter().map(|c| c.0.clone()).collect();
                    let prev = std::mem::replace(&mut self.adv_prev_cpu, now_cpu);
                    s.cpu.retain(|c| prev.contains(&c.0));
                    self.adv_scan_seen = s.at;
                    true
                }
                _ => false,
            }
        };
        if fresh {
            if self.adv_state.startup_known.is_none() {
                if let Some(s) = self.shared.lock().ok().and_then(|g| g.scan.clone()) {
                    self.adv_state.startup_known = Some(s.startup.clone());
                    crate::advisor::save_state(&self.adv_state_path, &self.adv_state);
                }
            }
            self.refresh_tips(cfg);
        }
    }

    fn refresh_tips(&mut self, cfg: &Config) {
        let Some(scan) = self.shared.lock().ok().and_then(|g| g.scan.clone()) else { return };
        let lim = crate::advisor::TipLimits {
            junk_gb: cfg.advisor_junk_gb as f64,
            unused_days: cfg.advisor_unused_days,
            uptime_days: cfg.advisor_uptime_days,
        };
        self.tips = if cfg.show_advisor {
            crate::advisor::tips(&scan, &self.adv_state, &lim, &cfg.language)
        } else {
            Vec::new()
        };
        if !self.smoke {
            crate::advisor::write_tips_file(&self.clawd_home(cfg), &self.tips, scan.at, cfg.advisor_interval_minutes);
        }
    }

    /// Tips not shown before in this run: Clawd waves once for them.
    pub fn take_new_tips(&mut self) -> usize {
        let mut n = 0;
        for t in &self.tips {
            if self.adv_seen_sigs.insert(t.sig.clone()) {
                n += 1;
            }
        }
        n
    }

    pub fn badge_info(&self, cfg: &Config) -> PanelBadgeInfo {
        let any_enabled = cfg.show_chat
            || cfg.show_reminders
            || cfg.show_tasks
            || cfg.show_actions
            || cfg.show_lists
            || cfg.show_advisor;
        if !any_enabled {
            return PanelBadgeInfo::default();
        }
        let due_n = self.due_reminders.len();
        if due_n > 0 {
            PanelBadgeInfo {
                visible: true,
                icon_text: "!".to_string(),
                count_text: due_n.to_string(),
                color: Color::rgb(0xFB, 0xBF, 0x24),
                tooltip: format!("{} reminder(s) due — click to open Clawd's panel", due_n),
            }
        } else if !self.tips.is_empty() {
            PanelBadgeInfo {
                visible: true,
                icon_text: "\u{2726}".to_string(),
                count_text: self.tips.len().to_string(),
                color: Color::rgb(0x60, 0xA5, 0xFA),
                tooltip: crate::i18n::tr_fmt(&cfg.language, "Clawd's tips: {0}", &[&self.tips.len().to_string()]),
            }
        } else {
            PanelBadgeInfo {
                visible: true,
                icon_text: "\u{2726}".to_string(), // ✦
                count_text: String::new(),
                color: Color::rgb(0x8B, 0x8B, 0x94),
                tooltip: tr(&cfg.language, "Open Clawd's panel").to_string(),
            }
        }
    }

    pub fn on_char(&mut self, ch: char, cfg: &Config) -> bool {
        if !self.open || !self.input_focused {
            return false;
        }
        if ch == '\x08' {
            self.input_buf.pop();
            return true;
        }
        if ch == '\r' || ch == '\n' {
            self.submit_input(cfg);
            return true;
        }
        if ch >= ' ' && self.input_buf.len() < 500 {
            self.input_buf.push(ch);
            return true;
        }
        false
    }

    pub fn submit_input(&mut self, cfg: &Config) {
        let text = self.input_buf.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.input_buf.clear();
        let home = self.clawd_home(cfg);

        match self.tab {
            "chat" => {
                let tips = self.tips.clone();
                let remote = self.feed.items.clone();
                self.engine.send(&text, false, &[], cfg, &home, &crate::clawd::ContextInputs { tips: &tips, remote: &remote });
            }
            "reminders" => {
                // "tomorrow 10 call Alex", "call Alex in 2 hours", "+30m stretch"; else in an hour
                let (at, body) = parse_quick_reminder(&text, &cfg.language);
                let _ = create_reminder_file(&home, at, &body, "");
            }
            "lists" => {
                add_list_items(&home, &self.selected_list, &text);
            }
            "tasks" => {
                // "<how often>: <what to do>": "10m: check the inbox", "09:00, 18:00: news", "every 2 hours 8-23: ..."
                let parsed = text.split_once(':').and_then(|(a, b)| {
                    crate::clawd::read_task_schedule(a).map(|s| (s, b.trim().to_string()))
                }).or_else(|| {
                    // "09:00, 18:00: ..." splits at the first colon of the time: try the last one
                    text.rsplit_once(": ").and_then(|(a, b)| crate::clawd::read_task_schedule(a).map(|s| (s, b.trim().to_string())))
                });
                match parsed {
                    Some(((every, at, hours), prompt)) if !prompt.is_empty() => {
                        let mut name: String = prompt.split_whitespace().take(4).collect::<Vec<_>>().join(" ");
                        name = name.chars().filter(|c| c.is_alphanumeric() || *c == ' ').take(28).collect::<String>().trim().to_string();
                        if name.is_empty() {
                            name = "Task".into();
                        }
                        let existing: Vec<String> = crate::clawd::load_tasks(&home).into_iter().map(|t| t.name).collect();
                        let base = name.clone();
                        let mut i = 2;
                        while existing.contains(&name) {
                            name = format!("{} {}", base, i);
                            i += 1;
                        }
                        let mut head = std::collections::HashMap::new();
                        head.insert("every".to_string(), every);
                        head.insert("at".to_string(), at);
                        head.insert("hours".to_string(), hours);
                        let _ = crate::clawd::write_task_file(&home, &name, &head, &prompt);
                        self.task_msg.clear();
                    }
                    _ => {
                        self.input_buf = text.clone();
                        self.task_msg = tr(&cfg.language, "How often: 10m, 2h, 1d or 09:00, 18:00; hours 8-23").to_string();
                    }
                }
            }
            "actions" => {
                // Format: "Name | command"
                let (name, cmd) = text
                    .split_once('|')
                    .map(|(a, b)| (a.trim(), b.trim()))
                    .unwrap_or(("Quick Action", text.as_str()));
                let _ = create_action_file(&home, name, "command", cmd);
            }
            _ => {}
        }
    }

    pub fn handle_click(&mut self, id: &str, cfg: &Config) -> bool {
        if id == "pnl:close" {
            self.open = false;
            return true;
        }
        if id == "pnl:input" {
            self.input_focused = true;
            return false;
        }
        if id == "pnl:submit" {
            self.submit_input(cfg);
            return false;
        }
        if id == "pnl:open_home" {
            open_url_or_path(&self.clawd_home(cfg).to_string_lossy());
            return false;
        }
        if id == "pnl:scan_pc" {
            self.scan_pc_now(cfg);
            return false;
        }
        if let Some(i) = id.strip_prefix("pnl:tip_act:").and_then(|s| s.parse::<usize>().ok()) {
            if let Some(tip) = self.tips.get(i) {
                if !tip.act.is_empty() {
                    open_url_or_path(&tip.act);
                }
            }
            return false;
        }
        if let Some(i) = id.strip_prefix("pnl:tip_close:").and_then(|s| s.parse::<usize>().ok()) {
            if let Some(tip) = self.tips.get(i).cloned() {
                if let Some(scan) = self.shared.lock().ok().and_then(|g| g.scan.clone()) {
                    crate::advisor::dismiss(&mut self.adv_state, &tip, &scan);
                    crate::advisor::save_state(&self.adv_state_path, &self.adv_state);
                }
                self.refresh_tips(cfg);
            }
            return false;
        }

        if let Some(t) = id.strip_prefix("pnl:tab:") {
            for &cand in &["chat", "reminders", "lists", "tasks", "actions", "tips"] {
                if cand == t {
                    self.tab = cand;
                    self.scroll_y = 0.0;
                    break;
                }
            }
            return false;
        }

        let home = self.clawd_home(cfg);

        if let Some(idx_s) = id.strip_prefix("pnl:due_dismiss:") {
            if let Ok(i) = idx_s.parse::<usize>() {
                if i < self.due_reminders.len() {
                    self.due_reminders.remove(i);
                }
            }
            return false;
        }
        if let Some(idx_s) = id.strip_prefix("pnl:due_snooze:") {
            if let Ok(i) = idx_s.parse::<usize>() {
                if i < self.due_reminders.len() {
                    let item = self.due_reminders.remove(i);
                    let _ = create_reminder_file(
                        &home,
                        Local::now() + chrono::Duration::minutes(10),
                        &item.text,
                        "",
                    );
                }
            }
            return false;
        }
        if let Some(p_str) = id.strip_prefix("pnl:rem_del:") {
            let _ = std::fs::remove_file(p_str);
            return false;
        }
        if let Some(lname) = id.strip_prefix("pnl:list_sel:") {
            self.selected_list = lname.to_string();
            return false;
        }
        if let Some(idx_s) = id.strip_prefix("pnl:list_tog:") {
            if let Ok(line_idx) = idx_s.parse::<usize>() {
                toggle_list_item(&home, &self.selected_list, line_idx);
            }
            return false;
        }
        if id == "pnl:list_clear_done" {
            clear_done_list_items(&home, &self.selected_list);
            return false;
        }
        if let Some(rest) = id.strip_prefix("pnl:chat:") {
            let lang = cfg.language.clone();
            let tips = self.tips.clone();
                let remote = self.feed.items.clone();
            let inp = crate::clawd::ContextInputs { tips: &tips, remote: &remote };
            let (what, idx) = rest.split_once(':').map(|(a, b)| (a, b.parse::<usize>().unwrap_or(usize::MAX))).unwrap_or((rest, usize::MAX));
            match what {
                "run" => self.engine.start_run(idx, &home, &lang),
                "refine" => {
                    self.engine.refining = true;
                    self.input_focused = true;
                }
                "skip" => self.engine.set_run_state(idx, "skipped", &home),
                "act_ok" => self.engine.approve_act(idx, cfg, &home, &inp),
                "act_skip" => self.engine.set_act_state(idx, "skipped", &home),
                "grant" => self.engine.grant(idx, &home, &lang),
                "grant_skip" => self.engine.set_grant_state(idx, "skipped", &home),
                "stop" => self.engine.stop_chat(&home, &lang),
                "new" => {
                    self.engine.reset_chat(&home);
                    self.feed.clear();
                }
                _ => {}
            }
            return false;
        }
        if let Some(name) = id.strip_prefix("pnl:task_run:") {
            self.engine.request_task_run(name);
            return false;
        }
        if let Some(name) = id.strip_prefix("pnl:task_pause:") {
            if let Some(t) = crate::clawd::load_tasks(&home).into_iter().find(|t| t.name == name) {
                crate::clawd::set_task_paused(&t, !t.paused);
            }
            return false;
        }
        if let Some(i) = id.strip_prefix("pnl:tip_do:").and_then(|s| s.parse::<usize>().ok()) {
            if let Some(tip) = self.tips.get(i).cloned() {
                self.tab = "chat";
                let tips = self.tips.clone();
                let remote = self.feed.items.clone();
                let msg = crate::i18n::tr_fmt(&cfg.language, "Do this tip: {0}", &[&tip.text]);
                self.engine.send(&msg, false, &[], cfg, &home, &crate::clawd::ContextInputs { tips: &tips, remote: &remote });
            }
            return false;
        }
        if let Some(i) = id.strip_prefix("pnl:tip_refine:").and_then(|s| s.parse::<usize>().ok()) {
            if let Some(tip) = self.tips.get(i) {
                self.engine.tip_ref = Some(tip.text.clone());
                self.tab = "chat";
                self.input_focused = true;
            }
            return false;
        }
        if let Some(p_str) = id.strip_prefix("pnl:task_del:") {
            let _ = std::fs::remove_file(p_str);
            return false;
        }
        if let Some(act_name) = id.strip_prefix("pnl:act_run:") {
            let actions = load_actions(&home);
            if let Some(act) = actions.into_iter().find(|a| a.name == act_name) {
                if act.kind == "command" {
                    let txt = act.text.clone();
                    let name = act.name.clone();
                    let shared = Arc::clone(&self.shared);
                    thread::spawn(move || {
                        let out = Command::new("powershell.exe")
                            .args(["-NoProfile", "-Command", &txt])
                            .stdin(Stdio::null())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::piped())
                            .creation_flags(CREATE_NO_WINDOW)
                            .output();
                        if let Ok(mut g) = shared.lock() {
                            g.action_status = match out {
                                Ok(o) if o.status.success() => format!("✓ {} completed", name),
                                Ok(o) => format!("✗ {} exited ({:?})", name, o.status.code()),
                                Err(e) => format!("✗ {}: {}", name, e),
                            };
                        }
                    });
                } else {
                    self.tab = "chat";
                    let tips = self.tips.clone();
                let remote = self.feed.items.clone();
                    self.engine.send(&act.text, false, &[], cfg, &home, &crate::clawd::ContextInputs { tips: &tips, remote: &remote });
                }
            }
            return false;
        }
        if let Some(p_str) = id.strip_prefix("pnl:act_del:") {
            let _ = std::fs::remove_file(p_str);
            return false;
        }
        false
    }

    pub fn draw(&mut self, cv: &mut Canvas<'_>, cfg: &Config) {
        let lang = &cfg.language;
        let home = self.clawd_home(cfg);
        let outer = RectF::new(6.0, 6.0, PANEL_DIP_W - 12.0, PANEL_DIP_H - 12.0);

        for (exp, dy, a) in [(5.0f32, 2.5f32, 26u8), (2.5, 1.5, 48)] {
            cv.fill_round_rect(
                RectF::new(outer.x - exp, outer.y - exp + dy, outer.w + exp * 2.0, outer.h + exp * 2.0),
                10.0 + exp,
                Color::argb(a, 0, 0, 0),
            );
        }
        cv.fill_round_rect(outer, 10.0, Color::rgb(0x18, 0x18, 0x1C));
        cv.stroke_round_rect(outer, 10.0, 1.0, Color::argb(0x33, 0xFF, 0xFF, 0xFF));

        // Header
        let hdr = RectF::new(outer.x, outer.y, outer.w, 36.0);
        cv.hit(hdr, "pnl:drag", "", false);
        cv.draw_text(
            "CLAWD PANEL",
            RectF::new(outer.x + 14.0, outer.y, 200.0, 36.0),
            10.5,
            FontWeightKind::Bold,
            Color::rgb(0xD7, 0x77, 0x57),
            TextAlign::Left,
            true,
            false,
        );
        let folder_btn = RectF::new(outer.x + outer.w - 64.0, outer.y + 6.0, 26.0, 24.0);
        cv.draw_text(
            "\u{1F4C1}",
            folder_btn,
            10.5,
            FontWeightKind::Regular,
            Color::rgb(0x9C, 0xA3, 0xAF),
            TextAlign::Center,
            true,
            false,
        );
        cv.hit(folder_btn, "pnl:open_home", "Open ~/Clawd", true);

        let close_btn = RectF::new(outer.x + outer.w - 32.0, outer.y + 6.0, 24.0, 24.0);
        cv.draw_text(
            "\u{2715}",
            close_btn,
            11.0,
            FontWeightKind::Regular,
            Color::rgb(0x9C, 0xA3, 0xAF),
            TextAlign::Center,
            true,
            false,
        );
        cv.hit(close_btn, "pnl:close", tr(lang, "Exit"), true);

        // Tabs
        let mut avail_tabs: Vec<(&str, &str)> = Vec::new();
        if cfg.show_chat {
            avail_tabs.push(("chat", tr(lang, "Chat")));
        }
        if cfg.show_reminders {
            avail_tabs.push(("reminders", tr(lang, "Reminders")));
        }
        if cfg.show_lists {
            avail_tabs.push(("lists", tr(lang, "Lists")));
        }
        if cfg.show_tasks {
            avail_tabs.push(("tasks", tr(lang, "Tasks")));
        }
        if cfg.show_actions {
            avail_tabs.push(("actions", tr(lang, "Actions")));
        }
        if cfg.show_advisor {
            avail_tabs.push(("tips", tr(lang, "Tips")));
        }
        if avail_tabs.is_empty() {
            avail_tabs.push(("tips", tr(lang, "Tips")));
        }
        if !avail_tabs.iter().any(|(id, _)| *id == self.tab) {
            self.tab = avail_tabs[0].0;
        }

        let tab_y = outer.y + 36.0;
        let mut tx = outer.x + 10.0;
        for (tid, tlbl) in &avail_tabs {
            let (lw, _) = cv
                .engine
                .measure_text(tlbl, false, 10.0, FontWeightKind::SemiBold, 100.0, false);
            let tw = lw + 13.0;
            let tr_r = RectF::new(tx, tab_y, tw, 24.0);
            let active = self.tab == *tid;
            cv.fill_round_rect(
                tr_r,
                5.5,
                if active {
                    Color::argb(0x28, 0xFF, 0xFF, 0xFF)
                } else {
                    Color::argb(0x0A, 0xFF, 0xFF, 0xFF)
                },
            );
            cv.draw_text(
                tlbl,
                tr_r,
                10.0,
                FontWeightKind::SemiBold,
                if active {
                    Color::WHITE
                } else {
                    Color::rgb(0x9C, 0xA3, 0xAF)
                },
                TextAlign::Center,
                true,
                false,
            );
            cv.hit(tr_r, format!("pnl:tab:{}", tid), "", true);
            tx += tw + 4.0;
        }
        cv.fill_rect(outer.x + 10.0, tab_y + 28.0, outer.w - 20.0, 1.0, Color::argb(0x1A, 0xFF, 0xFF, 0xFF));

        let has_input = matches!(self.tab, "chat" | "reminders" | "lists" | "tasks" | "actions");
        let input_bar_h = if has_input { 42.0 } else { 8.0 };
        let body_top = tab_y + 34.0;
        let body_h = (outer.y + outer.h - input_bar_h) - body_top;
        let body_r = RectF::new(outer.x + 12.0, body_top, outer.w - 24.0, body_h);

        cv.push_clip(body_r);
        let mut cy = body_r.y - self.scroll_y;
        let x0 = body_r.x;
        let cw = body_r.w - 6.0;

        match self.tab {
            "chat" => {
                let busy = self.engine.busy();
                let msgs = self.engine.chat.messages.clone();
                let remote = self.feed.items.clone();
                let mut ri = 0usize;
                // A message from the phone: a bubble with a small Remote Control mark
                let phone = |cv: &mut Canvas<'_>, m: &crate::clawd_session::RemoteItem, cy: &mut f32| {
                    let (_, th) = cv.engine.measure_text(&m.text, false, 10.0, FontWeightKind::Regular, cw - 18.0, true);
                    let bh = th.max(16.0) + 14.0 + 13.0;
                    cv.fill_round_rect(RectF::new(x0, *cy, cw, bh), 6.0,
                        if m.role == "user" { Color::argb(0x1F, 0x60, 0xA5, 0xFA) } else { Color::argb(0x14, 0xFF, 0xFF, 0xFF) });
                    cv.draw_text(&format!("\u{2197} {}", tr(lang, "Remote Control")), RectF::new(x0 + 9.0, *cy + 4.0, cw - 18.0, 12.0), 8.5,
                        FontWeightKind::Regular, Color::rgb(0x6B, 0x72, 0x80), TextAlign::Left, true, false);
                    cv.draw_text(&m.text, RectF::new(x0 + 9.0, *cy + 18.0, cw - 18.0, th.max(16.0)), 10.0, FontWeightKind::Regular,
                        Color::rgb(0xE4, 0xE4, 0xE7), TextAlign::Left, false, true);
                    *cy += bh + 6.0;
                };
                let mono = |cv: &mut Canvas<'_>, text: &str, x: f32, y: f32, w: f32| -> f32 {
                    let (_, th) = cv.engine.measure_text(text, true, 9.5, FontWeightKind::Regular, w - 10.0, true);
                    let h = th.min(120.0).max(14.0) + 8.0;
                    cv.fill_round_rect(RectF::new(x, y, w, h), 4.0, Color::rgb(0x14, 0x14, 0x16));
                    cv.push_clip(RectF::new(x, y, w, h));
                    cv.draw_text(text, RectF::new(x + 5.0, y + 4.0, w - 10.0, h - 8.0), 9.5, FontWeightKind::Regular,
                        Color::rgb(0xB4, 0xB4, 0xBC), TextAlign::Left, false, true);
                    cv.pop_clip();
                    h
                };
                let link = |cv: &mut Canvas<'_>, label: &str, x: f32, y: f32, col: Color, id: String| -> f32 {
                    let (lw, _) = cv.engine.measure_text(label, false, 9.5, FontWeightKind::SemiBold, 200.0, false);
                    let r = RectF::new(x, y, lw + 4.0, 16.0);
                    cv.draw_text(label, r, 9.5, FontWeightKind::SemiBold, col, TextAlign::Left, true, false);
                    cv.hit(r, id, "", true);
                    lw + 14.0
                };
                let state_text = |cv: &mut Canvas<'_>, label: &str, x: f32, y: f32, col: Color| {
                    cv.draw_text(label, RectF::new(x, y, cw, 16.0), 9.5, FontWeightKind::Regular, col, TextAlign::Left, true, false);
                };
                let (green, blue, grey) = (Color::rgb(0x4A, 0xDE, 0x80), Color::rgb(0x60, 0xA5, 0xFA), Color::rgb(0x6B, 0x72, 0x80));

                // "+": a new conversation
                let new_r = RectF::new(x0 + cw - 18.0, cy, 18.0, 16.0);
                cv.draw_text("+", new_r, 12.0, FontWeightKind::SemiBold, Color::rgb(0x8B, 0x8B, 0x94), TextAlign::Center, true, false);
                cv.hit(new_r, "pnl:chat:new", tr(lang, "New conversation here (on the phone - /clear in the chat)"), true);
                if msgs.is_empty() && remote.is_empty() {
                    cv.draw_text(
                        tr(lang, "Hi! Ask me anything about this computer, answer a tip (\"clean it all up\") or ask for a reminder: \"on Monday at 10 remind me to call the client\"."),
                        RectF::new(x0, cy + 2.0, cw - 24.0, 48.0), 10.0, FontWeightKind::Regular, Color::rgb(0x8B, 0x8B, 0x94),
                        TextAlign::Left, false, true);
                    cy += 54.0;
                } else {
                    cy += 18.0;
                }
                for (i, msg) in msgs.iter().enumerate() {
                    while ri < remote.len() && remote[ri].at <= msg.at {
                        phone(cv, &remote[ri], &mut cy);
                        ri += 1;
                    }
                    if msg.role == "note" {
                        let (_, th) = cv.engine.measure_text(&msg.text, false, 9.5, FontWeightKind::Regular, cw - 8.0, true);
                        cv.draw_text(&msg.text, RectF::new(x0 + 4.0, cy, cw - 8.0, th.max(14.0)), 9.5, FontWeightKind::Regular,
                            Color::rgb(0x8B, 0x8B, 0x94), TextAlign::Left, false, true);
                        cy += th.max(14.0) + 6.0;
                        continue;
                    }
                    let inner = cw - 18.0;
                    let (_, th) = if msg.text.is_empty() { (0.0, 0.0) } else {
                        cv.engine.measure_text(&msg.text, false, 10.0, FontWeightKind::Regular, inner, true)
                    };
                    // Measure the cards below the text first, to size the bubble
                    let mut extra = 0.0f32;
                    let code_h = |cv: &mut Canvas<'_>, s: &str| -> f32 {
                        let (_, h) = cv.engine.measure_text(s, true, 9.5, FontWeightKind::Regular, inner - 10.0, true);
                        h.min(120.0).max(14.0) + 8.0
                    };
                    if let Some(r) = &msg.run { extra += code_h(cv, &r.script) + 26.0; }
                    let act_txt = msg.act.as_ref().map(|a| a.calls.iter().map(|(t, i)| format!("{} {}", t.trim_start_matches("mcp__"), i)).collect::<Vec<_>>().join("\n"));
                    if let Some(a) = &act_txt { extra += code_h(cv, a) + 44.0; }
                    let grant_txt = msg.grant.as_ref().map(|g| g.rules.join("\n"));
                    if let Some(g) = &grant_txt { extra += code_h(cv, g) + 44.0; }
                    let bh = if msg.text.is_empty() { 0.0 } else { th.max(16.0) } + 14.0 + extra;
                    cv.fill_round_rect(RectF::new(x0, cy, cw, bh), 6.0,
                        if msg.role == "user" { Color::argb(0x1F, 0x60, 0xA5, 0xFA) } else { Color::argb(0x14, 0xFF, 0xFF, 0xFF) });
                    let mut y = cy + 7.0;
                    if !msg.text.is_empty() {
                        cv.draw_text(&msg.text, RectF::new(x0 + 9.0, y, inner, th.max(16.0)), 10.0, FontWeightKind::Regular,
                            Color::rgb(0xE4, 0xE4, 0xE7), TextAlign::Left, false, true);
                        y += th.max(16.0) + 4.0;
                    }
                    if let Some(r) = &msg.run {
                        y += mono(cv, &r.script, x0 + 9.0, y, inner) + 4.0;
                        let mut x = x0 + 9.0;
                        match r.state.as_str() {
                            "pending" => {
                                x += link(cv, tr(lang, "Run"), x, y, green, format!("pnl:chat:run:{}", i));
                                x += link(cv, tr(lang, "Refine"), x, y, blue, format!("pnl:chat:refine:{}", i));
                                link(cv, tr(lang, "Not now"), x, y, grey, format!("pnl:chat:skip:{}", i));
                            }
                            "running" => state_text(cv, tr(lang, "running..."), x, y, Color::rgb(0xFB, 0xBF, 0x24)),
                            "done" => {
                                let code = r.code.unwrap_or(0);
                                state_text(cv, &crate::i18n::tr_fmt(lang, "done, exit code {0}", &[&code.to_string()]), x, y,
                                    if code == 0 { green } else { Color::rgb(0xF8, 0x71, 0x71) });
                            }
                            "replaced" => state_text(cv, tr(lang, "replaced by a refinement"), x, y, grey),
                            _ => state_text(cv, tr(lang, "cancelled"), x, y, grey),
                        }
                        y += 22.0;
                    }
                    if let (Some(a), Some(txt)) = (&msg.act, &act_txt) {
                        state_text(cv, tr(lang, "Clawd wants to:"), x0 + 9.0, y, Color::rgb(0x8B, 0x8B, 0x94));
                        y += 18.0;
                        y += mono(cv, txt, x0 + 9.0, y, inner) + 4.0;
                        if a.state == "pending" {
                            let x = x0 + 9.0 + link(cv, tr(lang, "Run"), x0 + 9.0, y, green, format!("pnl:chat:act_ok:{}", i));
                            link(cv, tr(lang, "Not now"), x, y, grey, format!("pnl:chat:act_skip:{}", i));
                        } else {
                            let s = match a.state.as_str() { "approved" => "allowed", "replaced" => "replaced by a new message", _ => "cancelled" };
                            state_text(cv, tr(lang, s), x0 + 9.0, y, grey);
                        }
                        y += 22.0;
                    }
                    if let (Some(g), Some(txt)) = (&msg.grant, &grant_txt) {
                        state_text(cv, &crate::i18n::tr_fmt(lang, "Allow task \"{0}\" to use:", &[&g.task]), x0 + 9.0, y, Color::rgb(0x8B, 0x8B, 0x94));
                        y += 18.0;
                        y += mono(cv, txt, x0 + 9.0, y, inner) + 4.0;
                        if g.state == "pending" {
                            let x = x0 + 9.0 + link(cv, tr(lang, "Allow"), x0 + 9.0, y, green, format!("pnl:chat:grant:{}", i));
                            link(cv, tr(lang, "Not now"), x, y, grey, format!("pnl:chat:grant_skip:{}", i));
                        } else {
                            let s = match g.state.as_str() { "granted" => "allowed - the task runs again", "gone" => "the task is gone", _ => "not allowed" };
                            state_text(cv, tr(lang, s), x0 + 9.0, y, grey);
                        }
                    }
                    cy += bh + 6.0;
                }
                while ri < remote.len() {
                    phone(cv, &remote[ri], &mut cy);
                    ri += 1;
                }
                if busy {
                    cv.draw_text(&format!("{}...", tr(lang, "Clawd is thinking")), RectF::new(x0, cy, cw, 16.0), 9.5,
                        FontWeightKind::SemiBold, Color::rgb(0xD7, 0x77, 0x57), TextAlign::Left, false, false);
                    cy += 20.0;
                } else if self.engine.running_script() {
                    cv.draw_text(tr(lang, "running..."), RectF::new(x0, cy, cw, 16.0), 9.5,
                        FontWeightKind::SemiBold, Color::rgb(0xFB, 0xBF, 0x24), TextAlign::Left, false, false);
                    cy += 20.0;
                }
                // Keep the newest message in view
                if self.stick_to_bottom {
                    let total = (cy + self.scroll_y) - body_r.y;
                    self.scroll_y = (total - body_h).max(0.0);
                    self.stick_to_bottom = false;
                }
            }
            "reminders" => {
                let rems = load_reminders(&home, &self.fired_paths);
                if rems.is_empty() {
                    cv.draw_text(
                        "No upcoming reminders. Type e.g. `+30m Check build` or `17:00 Standup` below.",
                        RectF::new(x0, cy + 4.0, cw, 34.0),
                        9.5,
                        FontWeightKind::Regular,
                        Color::rgb(0x71, 0x71, 0x7A),
                        TextAlign::Left,
                        false,
                        true,
                    );
                    cy += 42.0;
                }
                for r in rems {
                    let row = RectF::new(x0, cy, cw, 28.0);
                    cv.fill_round_rect(row, 5.0, Color::argb(0x10, 0xFF, 0xFF, 0xFF));
                    let when = r.at.format("%d %b %H:%M").to_string();
                    cv.draw_text_ex(
                        &when,
                        true,
                        RectF::new(x0 + 8.0, cy, 86.0, 28.0),
                        9.0,
                        FontWeightKind::SemiBold,
                        Color::rgb(0x60, 0xA5, 0xFA),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    cv.draw_text(
                        &r.text,
                        RectF::new(x0 + 96.0, cy, cw - 124.0, 28.0),
                        10.0,
                        FontWeightKind::Regular,
                        Color::rgb(0xE4, 0xE4, 0xE7),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let del = RectF::new(x0 + cw - 24.0, cy + 4.0, 20.0, 20.0);
                    cv.draw_text(
                        "\u{2715}",
                        del,
                        9.5,
                        FontWeightKind::Regular,
                        Color::rgb(0x71, 0x71, 0x7A),
                        TextAlign::Center,
                        true,
                        false,
                    );
                    cv.hit(del, format!("pnl:rem_del:{}", r.path.display()), tr(lang, "Delete"), true);
                    cy += 32.0;
                }
            }
            "lists" => {
                let names = get_list_names(&home);
                if !names.contains(&self.selected_list) {
                    if let Some(first) = names.first() {
                        self.selected_list = first.clone();
                    }
                }
                let mut lx = x0;
                for n in &names {
                    let (nw, _) = cv
                        .engine
                        .measure_text(n, false, 9.5, FontWeightKind::SemiBold, 120.0, false);
                    let bw = nw + 14.0;
                    let r = RectF::new(lx, cy, bw, 21.0);
                    let sel = *n == self.selected_list;
                    cv.fill_round_rect(
                        r,
                        5.0,
                        if sel {
                            Color::argb(0x2E, 0x60, 0xA5, 0xFA)
                        } else {
                            Color::argb(0x12, 0xFF, 0xFF, 0xFF)
                        },
                    );
                    cv.draw_text(
                        n,
                        r,
                        9.5,
                        FontWeightKind::SemiBold,
                        Color::WHITE,
                        TextAlign::Center,
                        true,
                        false,
                    );
                    cv.hit(r, format!("pnl:list_sel:{}", n), "", true);
                    lx += bw + 5.0;
                }
                cy += 27.0;

                let (_, items) = read_list(&home, &self.selected_list);
                for it in &items {
                    let r = RectF::new(x0, cy, cw, 22.0);
                    let box_r = RectF::new(x0 + 2.0, cy + 4.0, 14.0, 14.0);
                    cv.fill_round_rect(
                        box_r,
                        3.0,
                        if it.done {
                            Color::rgb(0x4A, 0xDE, 0x80)
                        } else {
                            Color::argb(0x18, 0xFF, 0xFF, 0xFF)
                        },
                    );
                    if it.done {
                        cv.draw_text(
                            "\u{2713}",
                            box_r,
                            9.5,
                            FontWeightKind::Bold,
                            Color::rgb(0x10, 0x10, 0x14),
                            TextAlign::Center,
                            true,
                            false,
                        );
                    }
                    cv.draw_text(
                        &it.text,
                        RectF::new(x0 + 22.0, cy, cw - 24.0, 22.0),
                        10.0,
                        FontWeightKind::Regular,
                        if it.done {
                            Color::rgb(0x71, 0x71, 0x7A)
                        } else {
                            Color::rgb(0xE4, 0xE4, 0xE7)
                        },
                        TextAlign::Left,
                        true,
                        false,
                    );
                    cv.hit(r, format!("pnl:list_tog:{}", it.line_idx), "", true);
                    cy += 23.0;
                }
                if items.iter().any(|i| i.done) {
                    let clr = RectF::new(x0, cy + 4.0, 110.0, 22.0);
                    cv.fill_round_rect(clr, 5.0, Color::argb(0x16, 0xFF, 0xFF, 0xFF));
                    cv.draw_text(
                        "Clear checked",
                        clr,
                        9.0,
                        FontWeightKind::SemiBold,
                        Color::rgb(0x9C, 0xA3, 0xAF),
                        TextAlign::Center,
                        true,
                        false,
                    );
                    cv.hit(clr, "pnl:list_clear_done", "", true);
                    cy += 30.0;
                }
            }
            "tasks" => {
                let tasks = crate::clawd::load_tasks(&home);
                let st = self.engine.task_states();
                if !self.task_msg.is_empty() {
                    cv.draw_text(&self.task_msg, RectF::new(x0, cy, cw, 28.0), 9.5, FontWeightKind::Regular,
                        Color::rgb(0xF8, 0x71, 0x71), TextAlign::Left, false, true);
                    cy += 30.0;
                }
                if !cfg.show_tasks {
                    cv.draw_text("recurring tasks: turned off in Settings", RectF::new(x0, cy, cw, 16.0), 9.5, FontWeightKind::Regular,
                        Color::rgb(0x71, 0x71, 0x7A), TextAlign::Left, false, true);
                    cy += 22.0;
                }
                if tasks.is_empty() {
                    cv.draw_text(tr(lang, "No tasks yet. Add one below - Clawd will do it on schedule."), RectF::new(x0, cy + 2.0, cw, 30.0),
                        9.5, FontWeightKind::Regular, Color::rgb(0x8B, 0x8B, 0x94), TextAlign::Left, false, true);
                    cy += 34.0;
                    cv.draw_text("10m: check the inbox, tell me about letters from people", RectF::new(x0, cy, cw, 28.0), 9.0,
                        FontWeightKind::Regular, Color::rgb(0x71, 0x71, 0x7A), TextAlign::Left, false, true);
                    cy += 32.0;
                }
                for t in tasks {
                    let e = st.get(&t.name);
                    let when = crate::clawd::format_when(t.every, t.at.as_deref(), lang)
                        + &t.hours.map(|(a, b)| format!(", {}", crate::i18n::tr_fmt(lang, "from {0} to {1} h", &[&a.to_string(), &b.to_string()]))).unwrap_or_default();
                    let status = if self.engine.running_task() == Some(t.name.as_str()) {
                        (tr(lang, "running now").to_string(), Color::rgb(0xFB, 0xBF, 0x24))
                    } else if self.engine.queued(&t.name) {
                        (tr(lang, "queued").to_string(), Color::rgb(0xFB, 0xBF, 0x24))
                    } else if t.paused {
                        (tr(lang, "paused").to_string(), Color::rgb(0x8B, 0x8B, 0x94))
                    } else if let Some(p) = crate::clawd::Engine::budget_wait(&t, cfg, self.usage_pct) {
                        (crate::i18n::tr_fmt(lang, "waits: usage {0}%", &[&p.to_string()]), Color::rgb(0xFB, 0xBF, 0x24))
                    } else if let Some(err) = e.map(|e| e.error.clone()).filter(|x| !x.is_empty()) {
                        (crate::i18n::tr_fmt(lang, "failed: {0}", &[&err]), Color::rgb(0xF8, 0x71, 0x71))
                    } else if let Some(l) = e.and_then(|e| e.last) {
                        let last = e.and_then(|e| e.history.last()).map(|h| format!(" - {}", h.1)).unwrap_or_default();
                        (crate::i18n::tr_fmt(lang, "ran {0}", &[&l.format("%m-%d %H:%M").to_string()]) + &last, Color::rgb(0x8B, 0x8B, 0x94))
                    } else {
                        (tr(lang, "No runs yet.").to_string(), Color::rgb(0x71, 0x71, 0x7A))
                    };
                    let (_, sh) = cv.engine.measure_text(&status.0, false, 9.0, FontWeightKind::Regular, cw - 16.0, true);
                    let sh = sh.min(40.0).max(13.0);
                    let h = 18.0 + 15.0 + sh + 22.0;
                    cv.fill_round_rect(RectF::new(x0, cy, cw, h), 5.0, Color::argb(0x10, 0xFF, 0xFF, 0xFF));
                    cv.draw_text(&format!("{}  \u{00B7}  {}", t.name, when), RectF::new(x0 + 8.0, cy + 4.0, cw - 34.0, 15.0), 9.5,
                        FontWeightKind::SemiBold, Color::rgb(0xD4, 0xD4, 0xD8), TextAlign::Left, false, false);
                    cv.draw_text(&one_line_prompt(&t.prompt), RectF::new(x0 + 8.0, cy + 20.0, cw - 16.0, 14.0), 9.0,
                        FontWeightKind::Regular, Color::rgb(0xA1, 0xA1, 0xAA), TextAlign::Left, false, false);
                    cv.push_clip(RectF::new(x0, cy + 35.0, cw, sh));
                    cv.draw_text(&status.0, RectF::new(x0 + 8.0, cy + 35.0, cw - 16.0, sh), 9.0, FontWeightKind::Regular, status.1,
                        TextAlign::Left, false, true);
                    cv.pop_clip();
                    let by = cy + h - 20.0;
                    let mut bx = x0 + 8.0;
                    for (label, id, col) in [
                        (tr(lang, "Run now"), format!("pnl:task_run:{}", t.name), Color::rgb(0x4A, 0xDE, 0x80)),
                        (if t.paused { tr(lang, "Resume") } else { tr(lang, "Pause") }, format!("pnl:task_pause:{}", t.name), Color::rgb(0x60, 0xA5, 0xFA)),
                    ] {
                        let (lw, _) = cv.engine.measure_text(label, false, 9.0, FontWeightKind::SemiBold, 160.0, false);
                        let r = RectF::new(bx, by, lw + 4.0, 16.0);
                        cv.draw_text(label, r, 9.0, FontWeightKind::SemiBold, col, TextAlign::Left, true, false);
                        cv.hit(r, id, "", true);
                        bx += lw + 16.0;
                    }
                    let del = RectF::new(x0 + cw - 24.0, cy + 2.0, 20.0, 20.0);
                    cv.draw_text("\u{2715}", del, 9.5, FontWeightKind::Regular, Color::rgb(0x71, 0x71, 0x7A), TextAlign::Center, true, false);
                    cv.hit(del, format!("pnl:task_del:{}", t.path.display()), tr(lang, "Delete"), true);
                    cy += h + 6.0;
                }
            }
            "actions" => {
                let act_status = self
                    .shared
                    .lock()
                    .ok()
                    .map(|g| g.action_status.clone())
                    .unwrap_or_default();
                if !act_status.is_empty() {
                    cv.draw_text(
                        &act_status,
                        RectF::new(x0, cy, cw, 16.0),
                        9.5,
                        FontWeightKind::SemiBold,
                        Color::rgb(0x4A, 0xDE, 0x80),
                        TextAlign::Left,
                        false,
                        false,
                    );
                    cy += 20.0;
                }
                let actions = load_actions(&home);
                if actions.is_empty() {
                    cv.draw_text(
                        "No saved actions in ~/Clawd/actions. Type `Clean Temp | git status` below.",
                        RectF::new(x0, cy + 4.0, cw, 34.0),
                        9.5,
                        FontWeightKind::Regular,
                        Color::rgb(0x71, 0x71, 0x7A),
                        TextAlign::Left,
                        false,
                        true,
                    );
                    cy += 42.0;
                }
                for a in actions {
                    let r = RectF::new(x0, cy, cw, 32.0);
                    cv.fill_round_rect(r, 5.0, Color::argb(0x10, 0xFF, 0xFF, 0xFF));
                    cv.draw_text(
                        &format!("{} ({})", a.name, a.kind),
                        RectF::new(x0 + 8.0, cy, cw - 84.0, 32.0),
                        10.0,
                        FontWeightKind::SemiBold,
                        Color::rgb(0xE4, 0xE4, 0xE7),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let run_b = RectF::new(x0 + cw - 74.0, cy + 5.0, 44.0, 22.0);
                    cv.fill_round_rect(run_b, 4.5, Color::rgb(0x3B, 0x82, 0xF6));
                    cv.draw_text(
                        tr(lang, "Run"),
                        run_b,
                        9.5,
                        FontWeightKind::SemiBold,
                        Color::WHITE,
                        TextAlign::Center,
                        true,
                        false,
                    );
                    cv.hit(run_b, format!("pnl:act_run:{}", a.name), &a.text, true);

                    let del = RectF::new(x0 + cw - 24.0, cy + 6.0, 20.0, 20.0);
                    cv.draw_text(
                        "\u{2715}",
                        del,
                        9.5,
                        FontWeightKind::Regular,
                        Color::rgb(0x71, 0x71, 0x7A),
                        TextAlign::Center,
                        true,
                        false,
                    );
                    cv.hit(del, format!("pnl:act_del:{}", a.path.display()), tr(lang, "Delete"), true);
                    cy += 36.0;
                }
            }
            _ => {
                // Tips tab: each tip with its action and Dismiss
                let busy = self.scan_busy();
                let checked = self.adv_scan_seen;
                let status = if busy {
                    tr(lang, "looking...").to_string()
                } else if let Some(at) = checked {
                    crate::i18n::tr_fmt(lang, "checked at {0}", &[&at.format("%H:%M").to_string()])
                } else {
                    String::new()
                };
                if !status.is_empty() {
                    cv.draw_text(&status, RectF::new(x0, cy, cw, 14.0), 9.0, FontWeightKind::Regular,
                        Color::rgb(0x71, 0x71, 0x7A), TextAlign::Left, true, false);
                    cy += 18.0;
                }
                if self.tips.is_empty() && checked.is_some() && !busy {
                    cv.draw_text(tr(lang, "Nothing to suggest right now."), RectF::new(x0, cy, cw, 14.0), 10.0,
                        FontWeightKind::Regular, Color::rgb(0xA1, 0xA1, 0xAA), TextAlign::Left, true, false);
                    cy += 22.0;
                }
                for (i, tip) in self.tips.iter().enumerate() {
                    let (_, th) = cv
                        .engine
                        .measure_text(&tip.text, false, 10.0, FontWeightKind::Regular, cw - 14.0, true);
                    let bh = th.max(15.0) + 12.0 + 22.0;
                    cv.fill_round_rect(RectF::new(x0, cy, cw, bh), 5.0, Color::argb(0x10, 0xFF, 0xFF, 0xFF));
                    cv.draw_text(
                        &tip.text,
                        RectF::new(x0 + 7.0, cy + 6.0, cw - 14.0, th.max(15.0)),
                        10.0,
                        FontWeightKind::Regular,
                        Color::rgb(0xD4, 0xD4, 0xD8),
                        TextAlign::Left,
                        false,
                        true,
                    );
                    let by = cy + bh - 24.0;
                    let mut bx = x0 + 7.0;
                    if !tip.act.is_empty() {
                        let (lw, _) = cv.engine.measure_text(&tip.act_label, false, 9.0, FontWeightKind::SemiBold, 220.0, false);
                        let r = RectF::new(bx, by, lw + 16.0, 18.0);
                        cv.fill_round_rect(r, 4.0, Color::argb(0x22, 0xFF, 0xFF, 0xFF));
                        cv.draw_text(&tip.act_label, r, 9.0, FontWeightKind::SemiBold, Color::rgb(0xE4, 0xE4, 0xE7),
                            TextAlign::Center, true, false);
                        cv.hit(r, format!("pnl:tip_act:{}", i), "", true);
                        bx += r.w + 6.0;
                    }
                    for (label, id, col) in [
                        (tr(lang, "Do it"), format!("pnl:tip_do:{}", i), Color::rgb(0x4A, 0xDE, 0x80)),
                        (tr(lang, "Refine"), format!("pnl:tip_refine:{}", i), Color::rgb(0x60, 0xA5, 0xFA)),
                    ] {
                        let (lw, _) = cv.engine.measure_text(label, false, 9.0, FontWeightKind::SemiBold, 160.0, false);
                        let r = RectF::new(bx, by, lw + 12.0, 18.0);
                        cv.draw_text(label, r, 9.0, FontWeightKind::SemiBold, col, TextAlign::Center, true, false);
                        cv.hit(r, id, "", true);
                        bx += r.w + 4.0;
                    }
                    let close = tr(lang, "Dismiss");
                    let (lw, _) = cv.engine.measure_text(close, false, 9.0, FontWeightKind::Regular, 160.0, false);
                    let r = RectF::new(bx, by, lw + 16.0, 18.0);
                    cv.draw_text(close, r, 9.0, FontWeightKind::Regular, Color::rgb(0x8B, 0x8B, 0x94),
                        TextAlign::Center, true, false);
                    cv.hit(r, format!("pnl:tip_close:{}", i), "", true);
                    cy += bh + 6.0;
                }
                let scan_b = RectF::new(x0, cy + 4.0, 185.0, 24.0);
                cv.fill_round_rect(scan_b, 5.5, Color::argb(0x18, 0xFF, 0xFF, 0xFF));
                cv.draw_text(
                    tr(lang, "Look the computer over now"),
                    scan_b,
                    9.5,
                    FontWeightKind::SemiBold,
                    Color::rgb(0xD4, 0xD4, 0xD8),
                    TextAlign::Center,
                    true,
                    false,
                );
                cv.hit(scan_b, "pnl:scan_pc", "", true);
                cy += 34.0;
            }
        }

        let total_h = (cy + self.scroll_y) - body_r.y;
        self.max_scroll = (total_h - body_h).max(0.0);
        cv.pop_clip();

        // Bottom Input Bar
        if has_input {
            let iy = outer.y + outer.h - 36.0;
            let box_r = RectF::new(outer.x + 12.0, iy, outer.w - 86.0, 26.0);
            cv.fill_round_rect(box_r, 6.0, Color::rgb(0x10, 0x10, 0x14));
            cv.stroke_round_rect(
                box_r,
                6.0,
                1.0,
                if self.input_focused {
                    Color::rgb(0x60, 0xA5, 0xFA)
                } else {
                    Color::argb(0x28, 0xFF, 0xFF, 0xFF)
                },
            );
            let hint = match self.tab {
                "chat" if self.engine.tip_ref.is_some() => tr(lang, "What to do with this tip?"),
                "chat" if self.engine.refining => tr(lang, "What should change?"),
                "chat" => tr(lang, "Ask Clawd, or \"remind me in 20 min...\""),
                "reminders" => "tomorrow 10 call Alex",
                "tasks" => "10m: check the inbox",
                _ => "",
            };
            let (disp, col) = if self.input_buf.is_empty() && !hint.is_empty() {
                (format!("{}{}", if self.input_focused { "|" } else { "" }, hint), Color::rgb(0x71, 0x71, 0x7A))
            } else if self.input_focused {
                (format!("{}|", self.input_buf), Color::WHITE)
            } else {
                (self.input_buf.clone(), Color::WHITE)
            };
            cv.draw_text(
                &disp,
                RectF::new(box_r.x + 8.0, box_r.y, box_r.w - 16.0, box_r.h),
                10.0,
                FontWeightKind::Regular,
                col,
                TextAlign::Left,
                true,
                false,
            );
            cv.hit(box_r, "pnl:input", "", true);

            let sub_r = RectF::new(outer.x + outer.w - 68.0, iy, 56.0, 26.0);
            cv.fill_round_rect(sub_r, 6.0, Color::rgb(0xD7, 0x77, 0x57));
            let stop = self.tab == "chat" && self.engine.busy();
            let btn_lbl = if stop {
                tr(lang, "Stop")
            } else if self.tab == "chat" {
                tr(lang, "Send")
            } else {
                tr(lang, "Add")
            };
            cv.draw_text(
                btn_lbl,
                sub_r,
                10.0,
                FontWeightKind::SemiBold,
                Color::WHITE,
                TextAlign::Center,
                true,
                false,
            );
            cv.hit(sub_r, if stop { "pnl:chat:stop" } else { "pnl:submit" }, "", true);
        }
    }
}

// ------------------------------------------------------------ reminder pop-up ----
// A reminder that went off shows as a card in the bottom-right corner, above the tray,
// like a phone notification: put it off (+15m, +1h, +3h, tomorrow 9:00, or any time in
// the Reminders tab) or mark it done. It stays until answered; several stack up, the
// newest at the bottom. Port of lib/remind-popup.ps1 from clawd-usage-winwidget (MIT).

pub const POPUP_DIP_W: f32 = 286.0;
const POPUP_CARD_W: f32 = 270.0;

/// What a click on the pop-up asks the main window to do.
pub enum PopupAction {
    None,
    Redraw,
    /// Open the panel on the Reminders tab (the text is in the box already)
    OpenReminders,
}

impl ClawdPanel {
    fn popup_card_h(engine: &mut crate::render::D2DEngine, text: &str) -> f32 {
        let (_, th) = engine.measure_text(text, false, 12.5, FontWeightKind::Regular, POPUP_CARD_W - 24.0, true);
        9.0 + 16.0 + 4.0 + th.max(17.0) + 8.0 + 13.0 + 22.0 + 6.0 + 16.0 + 10.0
    }

    /// The pop-up's height in DIPs (0 - nothing to show).
    pub fn popup_height(&self, engine: &mut crate::render::D2DEngine) -> f32 {
        if self.due_reminders.is_empty() {
            return 0.0;
        }
        self.due_reminders.iter().map(|r| Self::popup_card_h(engine, &r.text) + 6.0).sum::<f32>() + 10.0
    }

    pub fn draw_popups(&self, cv: &mut Canvas<'_>, cfg: &Config) {
        let lang = cfg.language.as_str();
        let chips: Vec<String> = tr(lang, "+15m | +1h | +3h | tomorrow 9:00").split('|').map(|s| s.trim().to_string()).collect();
        let mut y = 5.0;
        for (i, r) in self.due_reminders.iter().enumerate() {
            let h = Self::popup_card_h(cv.engine, &r.text);
            let card = RectF::new(8.0, y, POPUP_CARD_W, h);
            for (exp, dy, a) in [(5.0f32, 2.5f32, 30u8), (2.5, 1.5, 60)] {
                cv.fill_round_rect(RectF::new(card.x - exp, card.y - exp + dy, card.w + exp * 2.0, card.h + exp * 2.0), 10.0 + exp, Color::argb(a, 0, 0, 0));
            }
            cv.fill_round_rect(card, 10.0, Color::rgb(0x1A, 0x1A, 0x1E));
            cv.stroke_round_rect(card, 10.0, 1.0, Color::rgb(0xD7, 0x77, 0x57));
            cv.hit(card, "pop:card", "", false);
            let (x0, w) = (card.x + 12.0, card.w - 24.0);
            let mut cy = card.y + 9.0;
            cv.draw_text("\u{23F0}", RectF::new(x0, cy, 14.0, 16.0), 10.0, FontWeightKind::Regular, Color::rgb(0xD7, 0x77, 0x57), TextAlign::Left, true, false);
            cv.draw_text(tr(lang, "Clawd reminds you"), RectF::new(x0 + 16.0, cy, w - 90.0, 16.0), 9.5, FontWeightKind::SemiBold,
                Color::rgb(0x8B, 0x8B, 0x94), TextAlign::Left, true, false);
            cv.draw_text(&r.at.format("%a %H:%M").to_string(), RectF::new(x0, cy, w, 16.0), 9.5, FontWeightKind::Regular,
                Color::rgb(0x6B, 0x72, 0x80), TextAlign::Right, true, false);
            cy += 20.0;
            let (_, th) = cv.engine.measure_text(&r.text, false, 12.5, FontWeightKind::Regular, w, true);
            cv.draw_text(&r.text, RectF::new(x0, cy, w, th.max(17.0)), 12.5, FontWeightKind::Regular, Color::rgb(0xF4, 0xF4, 0xF5),
                TextAlign::Left, false, true);
            cy += th.max(17.0) + 8.0;
            cv.draw_text(tr(lang, "LATER"), RectF::new(x0, cy, w, 12.0), 9.0, FontWeightKind::SemiBold, Color::rgb(0x6B, 0x72, 0x80),
                TextAlign::Left, true, false);
            cy += 15.0;
            let mut cx = x0;
            let mut list: Vec<(String, String)> = chips.iter().enumerate().map(|(k, c)| (c.clone(), format!("pop:later:{}:{}", i, k))).collect();
            list.push(("\u{2026}".to_string(), format!("pop:other:{}", i)));
            for (label, id) in list {
                let (lw, _) = cv.engine.measure_text(&label, false, 9.5, FontWeightKind::SemiBold, 140.0, false);
                let r_ = RectF::new(cx, cy, lw + 14.0, 19.0);
                cv.fill_round_rect(r_, 9.5, Color::argb(0x1C, 0xFF, 0xFF, 0xFF));
                cv.draw_text(&label, r_, 9.5, FontWeightKind::SemiBold, Color::rgb(0xD4, 0xD4, 0xD8), TextAlign::Center, true, false);
                cv.hit(r_, id, "", true);
                cx += r_.w + 4.0;
            }
            cy += 25.0;
            let done = tr(lang, "Done");
            let (lw, _) = cv.engine.measure_text(done, false, 10.5, FontWeightKind::SemiBold, 120.0, false);
            let dr = RectF::new(card.x + card.w - 12.0 - lw - 4.0, cy, lw + 4.0, 16.0);
            cv.draw_text(done, dr, 10.5, FontWeightKind::SemiBold, Color::rgb(0x4A, 0xDE, 0x80), TextAlign::Right, true, false);
            cv.hit(dr, format!("pop:done:{}", i), "", true);
            y += h + 6.0;
        }
    }

    pub fn handle_popup_click(&mut self, id: &str, cfg: &Config) -> PopupAction {
        let home = self.clawd_home(cfg);
        let lang = cfg.language.clone();
        let idx = |s: &str| s.parse::<usize>().ok();
        if let Some(i) = id.strip_prefix("pop:done:").and_then(idx) {
            if i < self.due_reminders.len() {
                self.due_reminders.remove(i);
            }
            return PopupAction::Redraw;
        }
        if let Some(rest) = id.strip_prefix("pop:later:") {
            let mut it = rest.split(':');
            if let (Some(i), Some(k)) = (it.next().and_then(idx), it.next().and_then(idx)) {
                let chips: Vec<String> = tr(&lang, "+15m | +1h | +3h | tomorrow 9:00").split('|').map(|s| s.trim().to_string()).collect();
                let at = chips.get(k).and_then(|c| crate::when::parse_when_at(c, Local::now(), lang != "en"));
                if let (Some(at), true) = (at, i < self.due_reminders.len()) {
                    // Put off: the reminder file again, for the new time; the fired copy goes
                    let r = self.due_reminders.remove(i);
                    let _ = create_reminder_file(&home, at, &r.text, "");
                    let _ = std::fs::remove_file(&r.path);
                    let note = crate::i18n::tr_fmt(&lang, "Put off to {0}: {1}", &[&at.format("%a %H:%M").to_string(), &r.text]);
                    self.engine.add_note(&home, &note);
                }
            }
            return PopupAction::Redraw;
        }
        if let Some(i) = id.strip_prefix("pop:other:").and_then(idx) {
            if i < self.due_reminders.len() {
                // Any other time: the Reminders tab with the text in the box
                let r = self.due_reminders.remove(i);
                let _ = std::fs::remove_file(&r.path);
                self.tab = "reminders";
                self.input_buf = format!("{} ", r.text);
                self.input_focused = true;
                return PopupAction::OpenReminders;
            }
        }
        PopupAction::None
    }
}

// ---- File Helpers matching clawd-usage-winwidget formats ----

fn walk_md_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().and_then(|s| s.to_str()) == Some("done") {
                continue;
            }
            walk_md_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("md") {
            out.push(p);
        }
    }
}

fn split_frontmatter(raw: &str) -> (String, String) {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| Regex::new(r"(?s)^\s*---\s*\r?\n(.*?)\r?\n---\s*\r?\n?(.*)$").unwrap());
    if let Some(c) = rx.captures(raw) {
        (c[1].to_string(), c[2].trim().to_string())
    } else {
        (String::new(), raw.trim().to_string())
    }
}

pub(crate) fn load_reminders(home: &Path, fired: &HashSet<PathBuf>) -> Vec<ReminderItem> {
    let root = home.join("reminders");
    let mut files = Vec::new();
    walk_md_files(&root, &mut files);
    let mut out = Vec::new();

    static RX_AT: OnceLock<Regex> = OnceLock::new();
    static RX_RP: OnceLock<Regex> = OnceLock::new();
    let rx_at = RX_AT.get_or_init(|| Regex::new(r"(?m)^\s*at:\s*(\S+)").unwrap());
    let rx_rp = RX_RP.get_or_init(|| Regex::new(r"(?m)^\s*repeat:\s*(\w+)").unwrap());

    for f in files {
        if fired.contains(&f) {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&f) else {
            continue;
        };
        let (fm, body) = split_frontmatter(&raw);
        let at_opt = rx_at.captures(&fm).and_then(|c| {
            let s = &c[1];
            DateTime::parse_from_rfc3339(s)
                .map(|d| d.with_timezone(&Local))
                .ok()
                .or_else(|| {
                    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M")
                        .ok()
                        .and_then(|ndt| Local.from_local_datetime(&ndt).single())
                })
        });
        let Some(at) = at_opt else { continue };
        let repeat = rx_rp
            .captures(&fm)
            .map(|c| c[1].to_ascii_lowercase())
            .unwrap_or_default();
        let text = if body.is_empty() {
            f.file_stem().and_then(|s| s.to_str()).unwrap_or("Reminder").to_string()
        } else {
            body
        };
        out.push(ReminderItem {
            path: f,
            at,
            text,
            repeat,
        });
    }
    out.sort_by_key(|r| r.at);
    out
}

pub(crate) fn create_reminder_file(home: &Path, at: DateTime<Local>, text: &str, repeat: &str) -> Option<PathBuf> {
    let dir = home.join("reminders").join(at.format("%Y-%m").to_string());
    std::fs::create_dir_all(&dir).ok()?;
    let safe_title: String = text
        .chars()
        .map(|c| if "\\/:*?\"<>|\r\n".contains(c) { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(50)
        .collect();
    let base = format!("{} {}", at.format("%Y-%m-%d %H-%M"), safe_title.trim());
    let mut path = dir.join(format!("{}.md", base));
    let mut i = 2;
    while path.exists() {
        path = dir.join(format!("{} ({}).md", base, i));
        i += 1;
    }
    let rep_line = if matches!(repeat, "daily" | "weekly" | "monthly" | "yearly") {
        format!("repeat: {}\n", repeat)
    } else {
        String::new()
    };
    let body = format!("---\nat: {}\n{}---\n{}\n", at.format("%Y-%m-%dT%H:%M"), rep_line, text);
    std::fs::write(&path, body.as_bytes()).ok()?;
    Some(path)
}

fn archive_due_reminder(home: &Path, r: &ReminderItem, now: DateTime<Local>) {
    let done_dir = home
        .join("reminders")
        .join("done")
        .join(r.at.format("%Y-%m").to_string());
    let _ = std::fs::create_dir_all(&done_dir);
    if let Some(fname) = r.path.file_name() {
        let _ = std::fs::rename(&r.path, done_dir.join(fname));
    }
    if !r.repeat.is_empty() {
        let mut next = r.at;
        while next <= now {
            next = match r.repeat.as_str() {
                "daily" => next + chrono::Duration::days(1),
                "weekly" => next + chrono::Duration::days(7),
                "monthly" => next + chrono::Duration::days(30),
                "yearly" => next.with_year(next.year() + 1).unwrap_or(next + chrono::Duration::days(365)),
                _ => break,
            };
        }
        if next > now {
            let _ = create_reminder_file(home, next, &r.text, &r.repeat);
        }
    }
}

fn parse_quick_reminder(input: &str, lang: &str) -> (DateTime<Local>, String) {
    crate::when::split_when_and_text(input, lang, Local::now())
}

pub(crate) fn get_list_names(home: &Path) -> Vec<String> {
    let dir = home.join("lists");
    if !dir.exists() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("Shopping.md"), b"# Shopping\n\n");
    }
    let mut names = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("md") {
                if let Some(st) = p.file_stem().and_then(|s| s.to_str()) {
                    names.push(st.to_string());
                }
            }
        }
    }
    names.sort();
    names
}

pub(crate) fn read_list(home: &Path, name: &str) -> (Vec<String>, Vec<ListItem>) {
    let path = home.join("lists").join(format!("{}.md", name));
    let raw = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<String> = raw.lines().map(|l| l.to_string()).collect();
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| Regex::new(r"^\s*[-*]\s+\[( |x|X)\]\s*(.*)$").unwrap());
    let mut items = Vec::new();
    for (idx, l) in lines.iter().enumerate() {
        if let Some(c) = rx.captures(l) {
            items.push(ListItem {
                line_idx: idx,
                done: &c[1] != " ",
                text: c[2].trim().to_string(),
            });
        }
    }
    (lines, items)
}

pub(crate) fn save_list(home: &Path, name: &str, lines: &[String]) {
    let dir = home.join("lists");
    let _ = std::fs::create_dir_all(&dir);
    let body = format!("{}\n", lines.join("\n"));
    let _ = std::fs::write(dir.join(format!("{}.md", name)), body.as_bytes());
}

pub(crate) fn add_list_items(home: &Path, name: &str, text: &str) {
    let (mut lines, _) = read_list(home, name);
    if lines.is_empty() {
        lines.push(format!("# {}", name));
        lines.push(String::new());
    }
    for part in text.split(&[',', ';', '\n'][..]) {
        let t = part.trim();
        if !t.is_empty() {
            lines.push(format!("- [ ] {}", t));
        }
    }
    save_list(home, name, &lines);
}

fn toggle_list_item(home: &Path, name: &str, line_idx: usize) {
    let (mut lines, items) = read_list(home, name);
    if let Some(it) = items.into_iter().find(|i| i.line_idx == line_idx) {
        if line_idx < lines.len() {
            lines[line_idx] = format!("- [{}] {}", if it.done { " " } else { "x" }, it.text);
            save_list(home, name, &lines);
        }
    }
}

fn clear_done_list_items(home: &Path, name: &str) {
    let (lines, items) = read_list(home, name);
    let drop_set: HashSet<usize> = items.into_iter().filter(|i| i.done).map(|i| i.line_idx).collect();
    let kept: Vec<String> = lines
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop_set.contains(i))
        .map(|(_, l)| l)
        .collect();
    save_list(home, name, &kept);
}

pub(crate) fn load_actions(home: &Path) -> Vec<ActionItem> {
    let dir = home.join("actions");
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    static RX_K: OnceLock<Regex> = OnceLock::new();
    let rx_k = RX_K.get_or_init(|| Regex::new(r"(?m)^\s*kind:\s*(\w+)").unwrap());

    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&p) else { continue };
        let (fm, text) = split_frontmatter(&raw);
        if text.is_empty() {
            continue;
        }
        let kind = rx_k
            .captures(&fm)
            .map(|c| c[1].to_ascii_lowercase())
            .unwrap_or_else(|| "command".to_string());
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("Action").to_string();
        out.push(ActionItem {
            name,
            path: p,
            kind,
            text,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn create_action_file(home: &Path, name: &str, kind: &str, text: &str) -> Option<PathBuf> {
    let dir = home.join("actions");
    std::fs::create_dir_all(&dir).ok()?;
    let safe: String = name
        .chars()
        .map(|c| if "\\/:*?\"<>|\r\n".contains(c) { ' ' } else { c })
        .collect();
    let path = dir.join(format!("{}.md", safe.trim()));
    let body = format!("---\nkind: {}\n---\n{}\n", kind, text);
    std::fs::write(&path, body.as_bytes()).ok()?;
    Some(path)
}

fn one_line_prompt(s: &str) -> String {
    let l = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if l.chars().count() > 70 {
        format!("{}…", l.chars().take(70).collect::<String>())
    } else {
        l
    }
}

#[cfg(test)]
mod popup_tests {
    use super::*;

    fn due(p: &mut ClawdPanel, home: &Path, text: &str) {
        let at = Local::now() - chrono::Duration::minutes(1);
        let path = create_reminder_file(home, at, text, "").unwrap();
        // As tick() does when it fires: the file moves to done\, the pop-up keeps that path
        let r = ReminderItem { path: path.clone(), at, text: text.into(), repeat: String::new() };
        archive_due_reminder(home, &r, Local::now());
        let done = home.join("reminders").join("done").join(at.format("%Y-%m").to_string()).join(path.file_name().unwrap());
        assert!(done.exists());
        p.due_reminders.push(ReminderItem { path: done, ..r });
    }

    #[test]
    fn put_off_done_and_other() {
        let cfg = Config::default();
        let mut p = ClawdPanel::new(true);
        let home = p.clawd_home(&cfg);
        let _ = std::fs::remove_dir_all(home.join("reminders"));
        due(&mut p, &home, "Call Alex");
        due(&mut p, &home, "Stretch");
        due(&mut p, &home, "Water plants");
        // +1h: a new reminder file, the fired copy gone, a note in the chat
        assert!(matches!(p.handle_popup_click("pop:later:0:1", &cfg), PopupAction::Redraw));
        assert_eq!(p.due_reminders.len(), 2);
        let left = load_reminders(&home, &Default::default());
        assert_eq!(left.len(), 1, "only the put-off one is pending");
        let mins = (left[0].at - Local::now()).num_minutes();
        assert!((58..=60).contains(&mins) && left[0].text == "Call Alex");
        assert!(p.engine.chat.messages.last().unwrap().text.starts_with("Put off to"));
        // Done: just gone from the stack
        p.handle_popup_click("pop:done:0", &cfg);
        assert_eq!(p.due_reminders.len(), 1);
        // Any other time: the Reminders tab with the text in the box
        assert!(matches!(p.handle_popup_click("pop:other:0", &cfg), PopupAction::OpenReminders));
        assert_eq!((p.tab, p.input_buf.as_str()), ("reminders", "Water plants "));
        assert!(p.due_reminders.is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }
}
