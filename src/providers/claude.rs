// Provider: Claude (claude -p /usage background probe + ~/.claude/sessions/*.json + ~/.claude/projects/**/*.jsonl)

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};
use regex::Regex;

use crate::config::{format_compact_tokens, format_reset_span, user_home_dir, Config};
use crate::i18n::{tr, tr_fmt, weekday_short};
use crate::jsonl::{read_file_tail_lines, JsonlStatsCache};
use crate::providers::{
    find_exe_on_path, format_model_short_name, process_start_filetime, walk_jsonl_files, ProcEntry,
    ProviderSnapshot, SessionInfo,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug)]
pub struct ClaudeModelWeek {
    pub name: String,
    pub pct: i32,
    pub reset: Option<DateTime<Local>>,
}

#[derive(Clone, Debug)]
pub struct ClaudeUsageData {
    pub session: Option<i32>,
    pub session_reset: Option<DateTime<Local>>,
    pub week: Option<i32>,
    pub week_reset: Option<DateTime<Local>>,
    pub models: Vec<ClaudeModelWeek>,
    pub req24: Option<i32>,
    pub sess24: Option<i32>,
    pub req7: Option<i32>,
    pub sess7: Option<i32>,
    pub at: DateTime<Local>,
}

pub fn parse_claude_reset_text(txt: &str, now: DateTime<Local>) -> Option<DateTime<Local>> {
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| {
        Regex::new(r"(?i)(?:([A-Za-z]{3})[a-z]*\s+(\d{1,2}),?\s*(?:at\s+)?)?(\d{1,2})(?::(\d{2}))?\s*([ap]m)")
            .unwrap()
    });
    let c = rx.captures(txt)?;
    let mut hour: u32 = c[3].parse::<u32>().ok()? % 12;
    if c[5].eq_ignore_ascii_case("pm") {
        hour += 12;
    }
    let min: u32 = c.get(4).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);

    if let (Some(mon_m), Some(day_m)) = (c.get(1), c.get(2)) {
        let month: u32 = match &mon_m.as_str().to_ascii_lowercase()[..3] {
            "jan" => 1,
            "feb" => 2,
            "mar" => 3,
            "apr" => 4,
            "may" => 5,
            "jun" => 6,
            "jul" => 7,
            "aug" => 8,
            "sep" => 9,
            "oct" => 10,
            "nov" => 11,
            "dec" => 12,
            _ => return None,
        };
        let day: u32 = day_m.as_str().parse().ok()?;
        let mut dt = Local.with_ymd_and_hms(now.year(), month, day, hour, min, 0).single()?;
        if dt < now - chrono::Duration::days(30) {
            dt = Local.with_ymd_and_hms(now.year() + 1, month, day, hour, min, 0).single()?;
        }
        Some(dt)
    } else {
        let mut dt = Local
            .with_ymd_and_hms(now.year(), now.month(), now.day(), hour, min, 0)
            .single()?;
        if dt < now - chrono::Duration::minutes(1) {
            dt += chrono::Duration::days(1);
        }
        Some(dt)
    }
}

pub fn parse_claude_usage_text(raw: &str) -> Option<ClaudeUsageData> {
    if raw.trim().is_empty() {
        return None;
    }
    static RX_SESS: OnceLock<Regex> = OnceLock::new();
    static RX_WEEK: OnceLock<Regex> = OnceLock::new();
    static RX_MOD: OnceLock<Regex> = OnceLock::new();
    static RX_24: OnceLock<Regex> = OnceLock::new();
    static RX_7: OnceLock<Regex> = OnceLock::new();

    let rx_sess = RX_SESS.get_or_init(|| {
        Regex::new(r"(?im)^\s*Current session:\s*(\d+)%(?:[^\r\n]*?resets\s+([^\r\n(]+))?").unwrap()
    });
    let rx_week = RX_WEEK.get_or_init(|| {
        Regex::new(r"(?im)^\s*Current week \(all models\):\s*(\d+)%(?:[^\r\n]*?resets\s+([^\r\n(]+))?").unwrap()
    });
    let rx_mod = RX_MOD.get_or_init(|| {
        Regex::new(r"(?im)^\s*Current week \(([A-Za-z0-9 ._-]+)\):\s*(\d+)%(?:[^\r\n]*?resets\s+([^\r\n(]+))?")
            .unwrap()
    });
    let rx_24 = RX_24.get_or_init(|| {
        Regex::new(r"(?im)^\s*Last 24h\D*(\d+)\s+requests?\D*(\d+)\s+sessions?").unwrap()
    });
    let rx_7 = RX_7.get_or_init(|| {
        Regex::new(r"(?im)^\s*Last 7d\D*(\d+)\s+requests?\D*(\d+)\s+sessions?").unwrap()
    });

    let now = Local::now();
    let mut session = None;
    let mut session_reset = None;
    if let Some(c) = rx_sess.captures(raw) {
        session = c[1].parse().ok();
        session_reset = c.get(2).and_then(|m| parse_claude_reset_text(m.as_str(), now));
    }

    let mut week = None;
    let mut week_reset = None;
    if let Some(c) = rx_week.captures(raw) {
        week = c[1].parse().ok();
        week_reset = c.get(2).and_then(|m| parse_claude_reset_text(m.as_str(), now));
    }

    let mut models = Vec::new();
    for c in rx_mod.captures_iter(raw) {
        let name = c[1].trim();
        if name.eq_ignore_ascii_case("all models") {
            continue;
        }
        if let Ok(pct) = c[2].parse::<i32>() {
            let reset = c.get(3).and_then(|m| parse_claude_reset_text(m.as_str(), now));
            models.push(ClaudeModelWeek {
                name: name.to_string(),
                pct,
                reset,
            });
        }
    }

    let (mut req24, mut sess24) = (None, None);
    if let Some(c) = rx_24.captures(raw) {
        req24 = c[1].parse().ok();
        sess24 = c[2].parse().ok();
    }
    let (mut req7, mut sess7) = (None, None);
    if let Some(c) = rx_7.captures(raw) {
        req7 = c[1].parse().ok();
        sess7 = c[2].parse().ok();
    }

    if session.is_none() && week.is_none() {
        return None;
    }

    Some(ClaudeUsageData {
        session,
        session_reset,
        week,
        week_reset,
        models,
        req24,
        sess24,
        req7,
        sess7,
        at: now,
    })
}

#[derive(Default)]
struct SharedProbe {
    usage: Option<ClaudeUsageData>,
    last_error: String,
    last_rise: Option<DateTime<Local>>,
    busy: bool,
    active_pid: Option<u32>,
    last_probe_at: Option<Instant>,
}

pub struct ClaudeProvider {
    pub exe: Option<PathBuf>,
    smoke: bool,
    shared: Arc<Mutex<SharedProbe>>,
    last_code_seen: Option<DateTime<Local>>,
}

impl ClaudeProvider {
    pub fn new(smoke: bool) -> Self {
        Self {
            exe: find_exe_on_path("claude"),
            smoke,
            shared: Arc::new(Mutex::new(SharedProbe::default())),
            last_code_seen: None,
        }
    }

    fn step_probe(&self, interval_secs: u64) {
        if self.smoke {
            return;
        }
        let Some(ref exe) = self.exe else {
            if let Ok(mut g) = self.shared.lock() {
                g.last_error = "claude CLI not found on PATH".to_string();
            }
            return;
        };

        let mut st = match self.shared.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if st.busy {
            return;
        }
        if let Some(prev) = st.last_probe_at {
            if prev.elapsed() < Duration::from_secs(interval_secs.max(30)) {
                return;
            }
        }
        st.last_probe_at = Some(Instant::now());
        st.busy = true;
        let exe_path = exe.clone();
        let shared = Arc::clone(&self.shared);

        thread::spawn(move || {
            let mut cmd = Command::new(&exe_path);
            cmd.args(["-p", "/usage", "--output-format", "text", "--no-session-persistence"])
                .current_dir(std::env::temp_dir())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .creation_flags(CREATE_NO_WINDOW);

            match cmd.spawn() {
                Ok(mut child) => {
                    if let Ok(mut g) = shared.lock() {
                        g.active_pid = Some(child.id());
                    }
                    let start = Instant::now();
                    let mut timed_out = false;
                    loop {
                        match child.try_wait() {
                            Ok(Some(_)) => break,
                            Ok(None) => {
                                if start.elapsed() > Duration::from_secs(60) {
                                    let _ = child.kill();
                                    timed_out = true;
                                    break;
                                }
                                thread::sleep(Duration::from_millis(120));
                            }
                            Err(_) => break,
                        }
                    }

                    let out = child.wait_with_output().ok();
                    if let Ok(mut g) = shared.lock() {
                        g.active_pid = None;
                        if timed_out {
                            g.last_error = "/usage timed out".to_string();
                        } else if let Some(output) = out {
                            let raw = String::from_utf8_lossy(&output.stdout);
                            if let Some(parsed) = parse_claude_usage_text(&raw) {
                                if let (Some(prev_s), Some(new_s)) =
                                    (g.usage.as_ref().and_then(|u| u.session), parsed.session)
                                {
                                    if new_s > prev_s {
                                        g.last_rise = Some(Local::now());
                                    }
                                }
                                g.usage = Some(parsed);
                                g.last_error.clear();
                            } else {
                                let err = String::from_utf8_lossy(&output.stderr);
                                let combined = format!("{}\n{}", raw, err);
                                g.last_error = combined
                                    .lines()
                                    .map(|l| l.trim())
                                    .find(|l| !l.is_empty())
                                    .unwrap_or("/usage returned nothing")
                                    .to_string();
                            }
                        }
                        g.busy = false;
                    }
                }
                Err(e) => {
                    if let Ok(mut g) = shared.lock() {
                        g.active_pid = None;
                        g.last_error = format!("could not start claude: {}", e);
                        g.busy = false;
                    }
                }
            }
        });
    }

    pub fn collect(
        &mut self,
        cfg: &Config,
        procs: &[ProcEntry],
        jsonl_cache: &mut JsonlStatsCache,
        remote_sessions: &[SessionInfo],
    ) -> ProviderSnapshot {
        self.step_probe(cfg.claude_usage_interval_seconds);
        let lang = &cfg.language;
        let now = Local::now();
        let cooldown_min = cfg.active_cooldown_minutes;

        let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| user_home_dir().join(".claude"));
        let sess_dir = claude_dir.join("sessions");
        let proj_dir = claude_dir.join("projects");

        let (usage_opt, last_error, last_rise, probe_pid) = {
            if let Ok(g) = self.shared.lock() {
                (g.usage.clone(), g.last_error.clone(), g.last_rise, g.active_pid)
            } else {
                (None, String::new(), None, None)
            }
        };

        let mut live_sess: Vec<SessionInfo> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&sess_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                let Ok(txt) = std::fs::read_to_string(&p) else {
                    continue;
                };
                let Ok(j) = serde_json::from_str::<serde_json::Value>(&txt) else {
                    continue;
                };
                let Some(pid) = j.get("pid").and_then(|v| v.as_u64()).map(|v| v as u32) else {
                    continue;
                };
                if Some(pid) == probe_pid {
                    continue;
                }
                let proc_match = procs.iter().find(|pr| pr.pid == pid);
                if proc_match.is_none() {
                    continue;
                }
                if let Some(expected_ft) = j.get("procStart").and_then(|v| v.as_i64()) {
                    let actual_ft = proc_match
                        .and_then(|pr| pr.start_filetime)
                        .or_else(|| process_start_filetime(pid));
                    if let Some(af) = actual_ft {
                        if (af - expected_ft).abs() > 50_000_000 {
                            continue;
                        }
                    }
                }
                let cwd = j.get("cwd").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let mut name = j.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if name.is_empty() && !cwd.is_empty() {
                    name = Path::new(&cwd)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&cwd)
                        .to_string();
                }
                let status = j.get("status").and_then(|v| v.as_str()).unwrap_or("");
                live_sess.push(SessionInfo {
                    name,
                    cwd,
                    busy: status == "busy",
                    waiting: status == "waiting",
                    waiting_for: j.get("waitingFor").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    session_id: j.get("sessionId").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    host: String::new(),
                    pid,
                    kind: j.get("kind").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    started_ms: j.get("startedAt").and_then(|v| v.as_i64()).unwrap_or(0),
                });
            }
        }

        for rs in remote_sessions {
            if rs.session_id.is_empty() || !live_sess.iter().any(|ls| ls.session_id == rs.session_id) {
                live_sess.push(rs.clone());
            }
        }

        let claude_procs_count = procs
            .iter()
            .filter(|pr| {
                if !pr.exe_name.eq_ignore_ascii_case("claude.exe") {
                    return false;
                }
                if Some(pr.pid) == probe_pid {
                    return false;
                }
                let Some(ref fp) = pr.full_path else {
                    return false;
                };
                let low = fp.to_ascii_lowercase();
                !low.contains("\\windowsapps\\claude_") && !low.contains("\\anthropicclaude\\app-")
            })
            .count();

        let mut latest_model = String::new();
        let mut eff_5h: i64 = 0;
        let mut tok_today: i64 = 0;
        let mut turns_today: u32 = 0;
        let now_sys = SystemTime::now();
        let day_cutoff = now_sys.checked_sub(Duration::from_secs(86400)).unwrap_or(SystemTime::UNIX_EPOCH);
        let win5h_cutoff = now_sys.checked_sub(Duration::from_secs(5 * 3600)).unwrap_or(SystemTime::UNIX_EPOCH);

        if proj_dir.is_dir() {
            let mut jsonls = Vec::new();
            walk_jsonl_files(&proj_dir, &mut jsonls);
            jsonls.sort_by(|a, b| b.1.cmp(&a.1));

            static RX_MOD: OnceLock<Regex> = OnceLock::new();
            let rx_mod = RX_MOD.get_or_init(|| Regex::new(r#""model"\s*:\s*"([^"]+)""#).unwrap());

            if let Some((newest, _)) = jsonls.first() {
                for line in read_file_tail_lines(newest, 65536) {
                    if let Some(c) = rx_mod.captures(&line) {
                        let m_name = &c[1];
                        if !m_name.starts_with('<') {
                            latest_model = m_name.to_string();
                        }
                    }
                }
            }

            for (jf, mtime) in jsonls.iter().filter(|(_, mt)| *mt >= day_cutoff).take(12) {
                let st = jsonl_cache.get(jf, 2_097_152);
                tok_today += st.tokens;
                turns_today += st.turns;
                if *mtime >= win5h_cutoff {
                    eff_5h += st.eff_tokens;
                }
            }
        }

        if !live_sess.is_empty() || claude_procs_count > 0 {
            self.last_code_seen = Some(now);
        }
        let probe_gap = (cfg.claude_usage_interval_seconds.max(30) + 30) as i64;
        let usage_rising = if let Some(lr) = last_rise {
            let recent = (now - lr).num_seconds() as f64 / 60.0 <= cooldown_min;
            let unexplained = match self.last_code_seen {
                None => true,
                Some(lcs) => (lr - lcs).num_seconds() > probe_gap,
            };
            recent && unexplained
        } else {
            false
        };

        let is_active = !live_sess.is_empty() || claude_procs_count > 0 || usage_rising;
        let busy_count = live_sess.iter().filter(|s| s.busy).count() as u32;
        let wait_count = live_sess.iter().filter(|s| s.waiting).count() as u32;
        let app_cfg = cfg.app("claude");
        let badge = format_model_short_name(if latest_model.is_empty() { "CLAUDE" } else { &latest_model });

        let sess_summary = if !live_sess.is_empty() {
            let base = tr_fmt(lang, "{0} CLI", &[&live_sess.len().to_string()]);
            let tail = if busy_count > 0 {
                tr_fmt(lang, " · {0} working", &[&busy_count.to_string()])
            } else if wait_count > 0 {
                tr_fmt(lang, " · {0} waiting", &[&wait_count.to_string()])
            } else {
                tr(lang, " · idle").to_string()
            };
            format!("{}{}", base, tail)
        } else if claude_procs_count > 0 {
            tr_fmt(lang, "Claude Code running ({0})", &[&claude_procs_count.to_string()])
        } else if usage_rising {
            tr(lang, "Usage rising (Claude app / web)").to_string()
        } else {
            tr(lang, "No active sessions").to_string()
        };

        if let Some(u) = usage_opt {
            let sess_pct = u.session.unwrap_or(0);
            let week_pct = u.week.unwrap_or(0);
            let hero_week = app_cfg.main_metric == "week" && u.week.is_some();
            let pct = if hero_week { week_pct } else { sess_pct };

            let sess_reset_txt = if let Some(sr) = u.session_reset {
                let span = format_reset_span(sr, lang);
                let wd = weekday_short(lang, sr.weekday().num_days_from_monday()).to_lowercase();
                let hr12 = match sr.hour() % 12 {
                    0 => 12,
                    h => h,
                };
                let ampm = if sr.hour() >= 12 { "pm" } else { "am" };
                format!(
                    "{} ({} {}:{:02}{})",
                    tr_fmt(lang, "resets in {0}", &[&span]),
                    wd,
                    hr12,
                    sr.minute(),
                    ampm
                )
            } else if sess_pct == 0 {
                tr(lang, "not started").to_string()
            } else {
                String::new()
            };

            let week_reset_txt = if let Some(wr) = u.week_reset {
                tr_fmt(lang, "resets in {0}", &[&format_reset_span(wr, lang)])
            } else {
                String::new()
            };

            let reset_txt = if hero_week {
                tr_fmt(lang, "Week {0}", &[&week_reset_txt])
            } else {
                tr_fmt(lang, "Session {0}", &[&sess_reset_txt])
            };

            let (r1_lbl, r1_pct, r1_val) = if hero_week {
                (
                    tr(lang, "CURRENT SESSION").to_string(),
                    sess_pct,
                    format!("{}% · {}", sess_pct, sess_reset_txt),
                )
            } else {
                (
                    tr(lang, "WEEK · ALL MODELS").to_string(),
                    week_pct,
                    format!("{}% · {}", week_pct, week_reset_txt),
                )
            };

            let (r2_lbl, r2_pct, r2_val) = if let Some(mw) = u.models.first() {
                let r_tail = if let Some(mr) = mw.reset {
                    format!(" · {}", tr_fmt(lang, "resets in {0}", &[&format_reset_span(mr, lang)]))
                } else {
                    String::new()
                };
                (
                    tr_fmt(lang, "WEEK · {0}", &[&mw.name.to_uppercase()]),
                    mw.pct,
                    format!("{}%{}", mw.pct, r_tail),
                )
            } else {
                (
                    tr(lang, "24H ACTIVITY (THIS PC)").to_string(),
                    ((turns_today as f64 * 100.0) / 250.0).round().min(100.0) as i32,
                    tr_fmt(
                        lang,
                        "{0} turns · {1} tok",
                        &[&turns_today.to_string(), &format_compact_tokens(tok_today)],
                    ),
                )
            };

            let age_s = (now - u.at).num_seconds().max(0);
            let age_txt = if age_s < 90 {
                tr_fmt(lang, "{0}s ago", &[&age_s.to_string()])
            } else {
                tr_fmt(lang, "{0}m ago", &[&(age_s / 60).to_string()])
            };
            let status_txt = if !last_error.is_empty() {
                tr_fmt(lang, "/usage stale ({0}): {1}", &[&age_txt, &last_error])
            } else {
                tr_fmt(lang, "Plan usage via /usage · {0}", &[&age_txt])
            };

            let day1 = if let (Some(r24), Some(s24)) = (u.req24, u.sess24) {
                tr_fmt(lang, "24h: {0} requests · {1} sessions", &[&r24.to_string(), &s24.to_string()])
            } else {
                tr_fmt(
                    lang,
                    "{0} turns · {1} tokens (24h)",
                    &[&turns_today.to_string(), &format_compact_tokens(tok_today)],
                )
            };
            let day2 = if let (Some(r7), Some(s7)) = (u.req7, u.sess7) {
                tr_fmt(lang, "7d: {0} requests · {1} sessions", &[&r7.to_string(), &s7.to_string()])
            } else {
                tr_fmt(
                    lang,
                    "Latest model: {0}",
                    &[if latest_model.is_empty() { "auto" } else { &latest_model }],
                )
            };

            ProviderSnapshot {
                id: "claude".to_string(),
                short: "CL".to_string(),
                title: "CLAUDE USAGE".to_string(),
                enabled: true,
                active: is_active,
                busy: busy_count,
                waiting: wait_count,
                model_badge: badge,
                is_estimate: false,
                pct,
                pct_5h: u.session,
                pct_week: u.week,
                pct2: if hero_week { u.session } else { u.week },
                reset_at: if hero_week { u.week_reset } else { u.session_reset },
                display_num: pct.to_string(),
                display_unit: "%".to_string(),
                main_color: "#FF4ADE80".to_string(),
                pill_color: "#FFD77757".to_string(),
                reset_line: reset_txt,
                row1_lbl: r1_lbl,
                row1_val: r1_val,
                row1_pct: r1_pct,
                row1_color: "#FF60A5FA".to_string(),
                row2_lbl: r2_lbl,
                row2_val: r2_val,
                row2_pct: r2_pct,
                row2_color: "#FFA78BFA".to_string(),
                sessions_txt: sess_summary,
                sessions_list: live_sess,
                status_page: "https://status.claude.com".to_string(),
                status_txt,
                day_line1: day1,
                day_line2: day2,
                spark_colors: Vec::new(),
            }
        } else {
            let target_5h = app_cfg.daily_token_target.max(150_000) as f64;
            let pct = ((eff_5h as f64 * 100.0) / target_5h).round().clamp(0.0, 99.0) as i32;
            let reset_txt = if !last_error.is_empty() {
                tr_fmt(lang, "Real usage unavailable: {0}", &[&last_error])
            } else {
                tr(lang, "Fetching real usage from claude /usage...").to_string()
            };

            ProviderSnapshot {
                id: "claude".to_string(),
                short: "CL".to_string(),
                title: "CLAUDE USAGE".to_string(),
                enabled: true,
                active: is_active,
                busy: busy_count,
                waiting: wait_count,
                model_badge: badge,
                is_estimate: true,
                pct,
                pct_5h: None,
                pct_week: None,
                pct2: None,
                reset_at: None,
                display_num: format!("~{}", pct),
                display_unit: "%".to_string(),
                main_color: "#FF4ADE80".to_string(),
                pill_color: "#FFD77757".to_string(),
                reset_line: reset_txt,
                row1_lbl: tr(lang, "24H ACTIVITY (THIS PC)").to_string(),
                row1_val: tr_fmt(
                    lang,
                    "{0} turns · {1} tok",
                    &[&turns_today.to_string(), &format_compact_tokens(tok_today)],
                ),
                row1_pct: ((turns_today as f64 * 100.0) / 250.0).round().min(100.0) as i32,
                row1_color: "#FF60A5FA".to_string(),
                row2_lbl: tr(lang, "LOCAL 5H ESTIMATE").to_string(),
                row2_val: tr_fmt(lang, "{0} weighted tok", &[&format_compact_tokens(eff_5h)]),
                row2_pct: pct,
                row2_color: "#FFA78BFA".to_string(),
                sessions_txt: sess_summary,
                sessions_list: live_sess,
                status_page: "https://status.claude.com".to_string(),
                status_txt: tr(lang, "Estimate from local logs (not your plan limit)").to_string(),
                day_line1: tr_fmt(
                    lang,
                    "{0} turns · {1} tokens (24h)",
                    &[&turns_today.to_string(), &format_compact_tokens(tok_today)],
                ),
                day_line2: tr_fmt(
                    lang,
                    "Latest model: {0}",
                    &[if latest_model.is_empty() { "auto" } else { &latest_model }],
                ),
                spark_colors: Vec::new(),
            }
        }
    }
}
