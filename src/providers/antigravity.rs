// Provider: Antigravity (agy -p /usage background probe + ~/.gemini/antigravity/brain/*/.system_generated/logs/transcript.jsonl)

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Local};
use indexmap::IndexMap;
use regex::Regex;

use crate::config::{format_compact_tokens, format_reset_span, user_home_dir, Config};
use crate::i18n::{tr, tr_fmt};
use crate::jsonl::{read_file_tail_lines, JsonlStatsCache};
use crate::providers::{find_exe_on_path, format_model_short_name, ProcEntry, ProviderSnapshot};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, Default)]
pub struct AgQuotaGroup {
    pub name: String,
    pub five_used: Option<i32>,
    pub five_reset: Option<DateTime<Local>>,
    pub week_used: Option<i32>,
    pub week_reset: Option<DateTime<Local>>,
}

#[derive(Clone, Debug)]
pub struct AgQuotaData {
    pub groups: IndexMap<String, AgQuotaGroup>,
    pub at: DateTime<Local>,
}

pub fn parse_agy_usage_text(raw: &str) -> Option<AgQuotaData> {
    if raw.trim().is_empty() {
        return None;
    }
    static RX: OnceLock<Regex> = OnceLock::new();
    let rx = RX.get_or_init(|| {
        Regex::new(r"(?im)^\s*(.+?)\t+(Weekly|Five Hour) Limit Remaining\t+(\d+)%(?:\t+(\S+))?").unwrap()
    });

    let mut groups: IndexMap<String, AgQuotaGroup> = IndexMap::new();
    for c in rx.captures_iter(raw) {
        let name = c[1].trim().to_string();
        let entry = groups.entry(name.clone()).or_insert_with(|| AgQuotaGroup {
            name: name.clone(),
            ..Default::default()
        });
        let rem: i32 = c[3].parse().unwrap_or(100);
        let used = (100 - rem).clamp(0, 100);
        let reset = c
            .get(4)
            .and_then(|m| DateTime::parse_from_rfc3339(m.as_str()).ok())
            .map(|dt| dt.with_timezone(&Local));

        if c[2].eq_ignore_ascii_case("Weekly") {
            entry.week_used = Some(used);
            entry.week_reset = reset;
        } else {
            entry.five_used = Some(used);
            entry.five_reset = reset;
        }
    }

    if groups.is_empty() {
        return None;
    }

    Some(AgQuotaData {
        groups,
        at: Local::now(),
    })
}

pub fn ag_window_used(used: Option<i32>, reset: Option<DateTime<Local>>, now: DateTime<Local>) -> Option<i32> {
    let u = used?;
    if let Some(r) = reset {
        if r < now {
            return Some(0);
        }
    }
    Some(u)
}

#[derive(Default)]
struct SharedAgProbe {
    quota: Option<AgQuotaData>,
    last_error: String,
    busy: bool,
    active_pid: Option<u32>,
    last_probe_at: Option<Instant>,
}

pub struct AntigravityProvider {
    pub exe: Option<PathBuf>,
    smoke: bool,
    shared: Arc<Mutex<SharedAgProbe>>,
}

impl AntigravityProvider {
    pub fn new(smoke: bool) -> Self {
        Self {
            exe: find_exe_on_path("agy"),
            smoke,
            shared: Arc::new(Mutex::new(SharedAgProbe::default())),
        }
    }

    fn step_probe(&self, interval_secs: u64) {
        if self.smoke {
            return;
        }
        let Some(ref exe) = self.exe else {
            if let Ok(mut g) = self.shared.lock() {
                g.last_error = "Antigravity CLI (agy) not found on PATH".to_string();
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
            let log_file = std::env::temp_dir().join(format!("aiw-antigravity-cli-{}.log", std::process::id()));
            let mut cmd = Command::new(&exe_path);
            cmd.args([
                "-p",
                "/usage",
                "--output-format",
                "text",
                "--print-timeout",
                "45s",
                "--log-file",
            ])
            .arg(&log_file)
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
                            if let Some(parsed) = parse_agy_usage_text(&raw) {
                                g.quota = Some(parsed);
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
                        g.last_error = format!("could not start agy: {}", e);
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
    ) -> ProviderSnapshot {
        self.step_probe(cfg.antigravity_usage_interval_seconds);
        let lang = &cfg.language;
        let now = Local::now();
        let now_sys = SystemTime::now();
        let brain_dir = user_home_dir().join(".gemini").join("antigravity").join("brain");

        let (quota_opt, last_error, probe_pid) = {
            if let Ok(g) = self.shared.lock() {
                (g.quota.clone(), g.last_error.clone(), g.active_pid)
            } else {
                (None, String::new(), None)
            }
        };

        let ide_procs = procs
            .iter()
            .filter(|pr| pr.exe_name.eq_ignore_ascii_case("antigravity.exe"))
            .count();
        let cli_procs = procs
            .iter()
            .filter(|pr| pr.exe_name.eq_ignore_ascii_case("agy.exe") && Some(pr.pid) != probe_pid)
            .count();

        let mut latest_model = String::new();
        let mut busy_count = 0u32;
        let mut active_convs = 0u32;
        let mut subagent_runs = 0u32;
        let mut tok_today: i64 = 0;
        let mut eff_5h: i64 = 0;
        let mut latest_ctx: i64 = 0;
        let mut steps_today = 0u32;

        let day_cutoff = now_sys.checked_sub(Duration::from_secs(86400)).unwrap_or(SystemTime::UNIX_EPOCH);
        let win5h_cutoff = now_sys.checked_sub(Duration::from_secs(5 * 3600)).unwrap_or(SystemTime::UNIX_EPOCH);

        if let Ok(rd) = std::fs::read_dir(&brain_dir) {
            let mut t_files: Vec<(PathBuf, SystemTime)> = Vec::new();
            for entry in rd.flatten() {
                let tf = entry
                    .path()
                    .join(".system_generated")
                    .join("logs")
                    .join("transcript.jsonl");
                if let Ok(meta) = std::fs::metadata(&tf) {
                    if let Ok(mt) = meta.modified() {
                        t_files.push((tf, mt));
                    }
                }
            }
            t_files.sort_by(|a, b| b.1.cmp(&a.1));

            for (_, mt) in &t_files {
                let age_s = now_sys.duration_since(*mt).map(|d| d.as_secs_f64()).unwrap_or(999999.0);
                if age_s <= 1800.0 {
                    active_convs += 1;
                }
                if age_s <= 25.0 {
                    busy_count += 1;
                }
            }

            if let Some((newest, _)) = t_files.first() {
                static RX_MOD: OnceLock<Regex> = OnceLock::new();
                static RX_IN: OnceLock<Regex> = OnceLock::new();
                static RX_CR: OnceLock<Regex> = OnceLock::new();
                let rx_mod = RX_MOD.get_or_init(|| Regex::new(r#""model"\s*:\s*"([^"]+)""#).unwrap());
                let rx_in = RX_IN.get_or_init(|| Regex::new(r#""input_tokens"\s*:\s*(\d+)"#).unwrap());
                let rx_cr = RX_CR.get_or_init(|| Regex::new(r#""cache_read_tokens"\s*:\s*(\d+)"#).unwrap());

                for line in read_file_tail_lines(newest, 65536) {
                    if let Some(c) = rx_mod.captures(&line) {
                        latest_model = c[1].to_string();
                    }
                    if let Some(ci) = rx_in.captures(&line) {
                        let in_tok: i64 = ci[1].parse().unwrap_or(0);
                        let cr_tok: i64 = rx_cr
                            .captures(&line)
                            .and_then(|c| c[1].parse().ok())
                            .unwrap_or(0);
                        if in_tok + cr_tok > 0 {
                            latest_ctx = in_tok + cr_tok;
                        }
                    }
                }
            }

            for (tf, mt) in t_files.iter().filter(|(_, mt)| *mt >= day_cutoff).take(10) {
                let st = jsonl_cache.get(tf, 2_097_152);
                tok_today += st.tokens;
                steps_today += st.turns;
                subagent_runs += st.subs;
                if *mt >= win5h_cutoff {
                    eff_5h += st.eff_tokens;
                }
            }
        }

        let is_active = ide_procs > 0 || cli_procs > 0;
        let app_cfg = cfg.app("antigravity");
        let ctx_pct = ((latest_ctx as f64 * 100.0) / 1_000_000.0).round().min(100.0) as i32;
        let badge = format_model_short_name(if latest_model.is_empty() {
            "GEMINI 4"
        } else {
            &latest_model
        });

        let sess_base = tr_fmt(lang, "{0} convs", &[&active_convs.max(1).to_string()]);
        let sess_tail = if busy_count > 0 {
            tr_fmt(lang, " · {0} streaming", &[&busy_count.to_string()])
        } else if cli_procs > 0 {
            " · CLI".to_string()
        } else {
            tr(lang, " · open").to_string()
        };
        let sess_txt = format!("{}{}", sess_base, sess_tail);
        let day1 = tr_fmt(
            lang,
            "{0} model steps · {1} tokens (24h)",
            &[&steps_today.to_string(), &format_compact_tokens(tok_today)],
        );
        let day2 = tr_fmt(
            lang,
            "Context: {0} / 1.0M · {1} subagent calls",
            &[&format_compact_tokens(latest_ctx), &subagent_runs.to_string()],
        );

        if let Some(q) = quota_opt {
            static RX_CG: OnceLock<Regex> = OnceLock::new();
            let rx_cg = RX_CG.get_or_init(|| Regex::new(r"(?i)claude|gpt|o\d").unwrap());
            let is_claude_gpt = rx_cg.is_match(&latest_model);

            let groups: Vec<&AgQuotaGroup> = q.groups.values().collect();
            let mine = groups
                .iter()
                .copied()
                .find(|g| {
                    let low = g.name.to_ascii_lowercase();
                    if is_claude_gpt {
                        low.contains("claude") || low.contains("gpt")
                    } else {
                        low.contains("gemini")
                    }
                })
                .or_else(|| groups.first().copied());

            if let Some(mine) = mine {
                let other = groups.iter().copied().find(|g| g.name != mine.name);
                let short_fn = |g: &AgQuotaGroup| -> String {
                    let low = g.name.to_ascii_lowercase();
                    if low.contains("gemini") {
                        "GEMINI".to_string()
                    } else if low.contains("claude") || low.contains("gpt") {
                        "CLAUDE+GPT".to_string()
                    } else {
                        g.name.to_uppercase()
                    }
                };
                let reset_in = |dt_opt: Option<DateTime<Local>>| -> String {
                    match dt_opt {
                        Some(dt) if dt > now => tr_fmt(lang, "resets in {0}", &[&format_reset_span(dt, lang)]),
                        Some(_) => tr(lang, "has reset").to_string(),
                        None => String::new(),
                    }
                };

                let five = ag_window_used(mine.five_used, mine.five_reset, now);
                let week = ag_window_used(mine.week_used, mine.week_reset, now);
                let hero_week = app_cfg.main_metric == "week" && week.is_some();
                let pct = if hero_week {
                    week.unwrap_or(0)
                } else {
                    five.or(week).unwrap_or(0)
                };
                let pct2 = if hero_week { five } else { week };
                let hero_reset = if hero_week { mine.week_reset } else { mine.five_reset };

                let mine_short = short_fn(mine);
                let hero_reset_txt = reset_in(hero_reset);
                let reset_txt = if hero_week {
                    tr_fmt(lang, "{0} weekly limit {1}", &[&mine_short, &hero_reset_txt])
                } else {
                    tr_fmt(lang, "{0} 5h limit {1}", &[&mine_short, &hero_reset_txt])
                };

                let (r1_lbl, r1_pct, r1_val) = if hero_week {
                    let f = five.unwrap_or(0);
                    (
                        format!("{} · 5H", mine_short),
                        f,
                        format!("{}% · {}", f, reset_in(mine.five_reset)),
                    )
                } else {
                    let w = week.unwrap_or(0);
                    (
                        format!("{} · WEEK", mine_short),
                        w,
                        format!("{}% · {}", w, reset_in(mine.week_reset)),
                    )
                };

                let (r2_lbl, r2_pct, r2_val) = if let Some(oth) = other {
                    let o5 = ag_window_used(oth.five_used, oth.five_reset, now).unwrap_or(0);
                    let ow = ag_window_used(oth.week_used, oth.week_reset, now).unwrap_or(0);
                    let tail = match oth.five_reset {
                        Some(or) if o5 >= 100 && or > now => {
                            tr_fmt(lang, " · back in {0}", &[&format_reset_span(or, lang)])
                        }
                        _ => String::new(),
                    };
                    (
                        format!("{} · 5H / WEEK", short_fn(oth)),
                        o5,
                        format!("{}% / {}%{}", o5, ow, tail),
                    )
                } else {
                    (
                        tr(lang, "ACTIVE CONTEXT · 1M").to_string(),
                        ctx_pct,
                        format!("{} / 1.0M", format_compact_tokens(latest_ctx)),
                    )
                };

                let age_s = (now - q.at).num_seconds().max(0);
                let age_txt = if age_s < 90 {
                    tr_fmt(lang, "{0}s ago", &[&age_s.to_string()])
                } else {
                    tr_fmt(lang, "{0}m ago", &[&(age_s / 60).to_string()])
                };
                let status_txt = if !last_error.is_empty() {
                    tr_fmt(lang, "agy /usage stale ({0}): {1}", &[&age_txt, &last_error])
                } else {
                    tr_fmt(lang, "Plan quotas via agy /usage · {0}", &[&age_txt])
                };

                return ProviderSnapshot {
                    id: "antigravity".to_string(),
                    short: "AG".to_string(),
                    title: "ANTIGRAVITY".to_string(),
                    enabled: true,
                    active: is_active,
                    busy: busy_count,
                    waiting: 0,
                    model_badge: badge,
                    is_estimate: false,
                    pct,
                    pct_5h: five,
                    pct_week: week,
                    pct2,
                    reset_at: hero_reset,
                    display_num: pct.to_string(),
                    display_unit: "%".to_string(),
                    main_color: "#FFA78BFA".to_string(),
                    pill_color: "#FFE0E7FF".to_string(),
                    reset_line: reset_txt,
                    row1_lbl: r1_lbl,
                    row1_val: r1_val,
                    row1_pct: r1_pct,
                    row1_color: "#FF818CF8".to_string(),
                    row2_lbl: r2_lbl,
                    row2_val: r2_val,
                    row2_pct: r2_pct,
                    row2_color: "#FFF472B6".to_string(),
                    sessions_txt: sess_txt,
                    sessions_list: Vec::new(),
                    status_page: String::new(),
                    status_txt,
                    day_line1: day1,
                    day_line2: day2,
                    spark_colors: Vec::new(),
                };
            }
        }

        let tok_target = app_cfg.daily_token_target.max(200_000) as f64;
        let pct = ((eff_5h as f64 * 100.0) / tok_target).round().clamp(0.0, 99.0) as i32;
        let reset_txt = if !last_error.is_empty() {
            tr_fmt(lang, "Real quota unavailable: {0}", &[&last_error])
        } else {
            tr(lang, "Fetching real quota from agy /usage...").to_string()
        };

        ProviderSnapshot {
            id: "antigravity".to_string(),
            short: "AG".to_string(),
            title: "ANTIGRAVITY".to_string(),
            enabled: true,
            active: is_active,
            busy: busy_count,
            waiting: 0,
            model_badge: badge.clone(),
            is_estimate: true,
            pct,
            pct_5h: None,
            pct_week: None,
            pct2: None,
            reset_at: None,
            display_num: format!("~{}", pct),
            display_unit: "%".to_string(),
            main_color: "#FFA78BFA".to_string(),
            pill_color: "#FFE0E7FF".to_string(),
            reset_line: reset_txt,
            row1_lbl: tr(lang, "ACTIVE CONTEXT · 1M").to_string(),
            row1_val: format!("{} / 1.0M", format_compact_tokens(latest_ctx)),
            row1_pct: ctx_pct,
            row1_color: "#FF818CF8".to_string(),
            row2_lbl: format!("{} · 24H", badge),
            row2_val: tr_fmt(
                lang,
                "{0} steps · {1} subagents",
                &[&steps_today.to_string(), &subagent_runs.to_string()],
            ),
            row2_pct: (steps_today as i32).min(100),
            row2_color: "#FFF472B6".to_string(),
            sessions_txt: sess_txt,
            sessions_list: Vec::new(),
            status_page: String::new(),
            status_txt: tr(lang, "Estimate from local logs (not a plan limit)").to_string(),
            day_line1: day1,
            day_line2: day2,
            spark_colors: Vec::new(),
        }
    }
}
