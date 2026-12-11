// Provider: Codex (~/.codex/sessions/**/*.jsonl + exact codex.exe process check)

use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, TimeZone};
use regex::Regex;

use crate::config::{format_compact_tokens, format_reset_span, user_home_dir, Config};
use crate::i18n::{tr, tr_fmt};
use crate::jsonl::{read_file_tail_lines, JsonlStatsCache};
use crate::providers::antigravity::ag_window_used;
use crate::providers::{format_model_short_name, walk_jsonl_files, ProcEntry, ProviderSnapshot};

#[derive(Clone, Debug, Default)]
pub struct CodexRateLimits {
    pub primary_pct: Option<i32>,
    pub primary_reset: Option<DateTime<Local>>,
    pub secondary_pct: Option<i32>,
    pub secondary_reset: Option<DateTime<Local>>,
}

pub fn parse_codex_rate_limits(lines: &[String], file_mtime_local: DateTime<Local>) -> (String, CodexRateLimits) {
    static RX_MOD: OnceLock<Regex> = OnceLock::new();
    static RX_PRIM: OnceLock<Regex> = OnceLock::new();
    static RX_SEC: OnceLock<Regex> = OnceLock::new();
    static RX_UP: OnceLock<Regex> = OnceLock::new();
    static RX_RA: OnceLock<Regex> = OnceLock::new();
    static RX_RI: OnceLock<Regex> = OnceLock::new();

    let rx_mod = RX_MOD.get_or_init(|| Regex::new(r#""model"\s*:\s*"([^"]+)""#).unwrap());
    let rx_prim = RX_PRIM.get_or_init(|| Regex::new(r#""primary"\s*:\s*\{([^}]*)\}"#).unwrap());
    let rx_sec = RX_SEC.get_or_init(|| Regex::new(r#""secondary"\s*:\s*\{([^}]*)\}"#).unwrap());
    let rx_up = RX_UP.get_or_init(|| Regex::new(r#""used_percent"\s*:\s*([\d.]+)"#).unwrap());
    let rx_ra = RX_RA.get_or_init(|| Regex::new(r#""resets_at"\s*:\s*(\d{10})"#).unwrap());
    let rx_ri = RX_RI.get_or_init(|| Regex::new(r#""resets_in_seconds"\s*:\s*(\d+)"#).unwrap());

    let mut latest_model = String::new();
    let mut rl = CodexRateLimits::default();

    for line in lines {
        if let Some(c) = rx_mod.captures(line) {
            latest_model = c[1].to_string();
        }
        if line.contains("rate_limits") {
            for (is_prim, rx_win) in [(true, rx_prim), (false, rx_sec)] {
                if let Some(mw) = rx_win.captures(line) {
                    let body = &mw[1];
                    if let Some(up) = rx_up.captures(body) {
                        if let Ok(val) = up[1].parse::<f64>() {
                            let p = val.round() as i32;
                            let rd = if let Some(ra) = rx_ra.captures(body) {
                                ra[1]
                                    .parse::<i64>()
                                    .ok()
                                    .and_then(|ts| Local.timestamp_opt(ts, 0).single())
                            } else if let Some(ri) = rx_ri.captures(body) {
                                ri[1]
                                    .parse::<i64>()
                                    .ok()
                                    .map(|sec| file_mtime_local + chrono::Duration::seconds(sec))
                            } else {
                                None
                            };
                            if is_prim {
                                rl.primary_pct = Some(p);
                                rl.primary_reset = rd;
                            } else {
                                rl.secondary_pct = Some(p);
                                rl.secondary_reset = rd;
                            }
                        }
                    }
                }
            }
        }
    }
    (latest_model, rl)
}

pub struct CodexProvider;

impl CodexProvider {
    pub fn new() -> Self {
        Self
    }

    pub fn collect(
        &mut self,
        cfg: &Config,
        procs: &[ProcEntry],
        jsonl_cache: &mut JsonlStatsCache,
    ) -> ProviderSnapshot {
        let lang = &cfg.language;
        let now = Local::now();
        let now_sys = SystemTime::now();
        let cooldown_min = cfg.active_cooldown_minutes;
        let sess_dir = user_home_dir().join(".codex").join("sessions");

        // Strictly check exact `codex.exe` (ignores `codex-windows-sandbox-service.exe`!)
        let codex_procs = procs
            .iter()
            .filter(|pr| pr.exe_name.eq_ignore_ascii_case("codex.exe"))
            .count();

        let mut latest_model = String::new();
        let mut recent_write = false;
        let mut busy = 0u32;
        let mut rl = CodexRateLimits::default();
        let mut tok_today: i64 = 0;
        let mut sess_today: usize = 0;
        let day_cutoff = now_sys.checked_sub(Duration::from_secs(86400)).unwrap_or(SystemTime::UNIX_EPOCH);

        if sess_dir.is_dir() {
            let mut files = Vec::new();
            walk_jsonl_files(&sess_dir, &mut files);
            files.sort_by(|a, b| b.1.cmp(&a.1));

            if let Some((newest, mtime)) = files.first() {
                let age_sec = now_sys.duration_since(*mtime).map(|d| d.as_secs_f64()).unwrap_or(999999.0);
                if (age_sec / 60.0) <= cooldown_min {
                    recent_write = true;
                }
                if age_sec <= 20.0 {
                    busy = 1;
                }
                let mtime_dt: DateTime<Local> = (*mtime).into();
                let lines = read_file_tail_lines(newest, 65536);
                let (m, parsed_rl) = parse_codex_rate_limits(&lines, mtime_dt);
                latest_model = m;
                rl = parsed_rl;
                // A session that has not had a reply yet has no limits in its log:
                // the previous sessions' logs still hold the current ones
                if rl.primary_pct.is_none() {
                    for (older, older_mtime) in files.iter().skip(1).take(5) {
                        let (_, older_rl) = parse_codex_rate_limits(&read_file_tail_lines(older, 65536), (*older_mtime).into());
                        if older_rl.primary_pct.is_some() {
                            rl = older_rl;
                            break;
                        }
                    }
                }
                // A window whose reset time has passed is back at 0, whatever the
                // last log line said (it is only rewritten on Codex's next reply)
                rl.primary_pct = ag_window_used(rl.primary_pct, rl.primary_reset, now);
                rl.secondary_pct = ag_window_used(rl.secondary_pct, rl.secondary_reset, now);

                let today_files: Vec<_> = files.iter().filter(|(_, mt)| *mt >= day_cutoff).collect();
                sess_today = today_files.len();
                for (tf, _) in today_files.into_iter().take(10) {
                    let st = jsonl_cache.get(tf, 2_097_152);
                    tok_today += st.tokens;
                }
            }
        }

        let is_active = codex_procs > 0;
        let app_cfg = cfg.app("codex");
        let tok_target = app_cfg.daily_token_target.max(100_000) as f64;
        let tok_pct = ((tok_today as f64 * 100.0) / tok_target).round().min(100.0) as i32;

        let is_estimate = rl.primary_pct.is_none();
        let pct = rl.primary_pct.unwrap_or(0);
        let badge = format_model_short_name(if latest_model.is_empty() {
            "GPT-CODEX"
        } else {
            &latest_model
        });

        let reset_txt = if is_estimate {
            tr(lang, "No limits yet: shown after Codex replies once").to_string()
        } else if let Some(rd) = rl.primary_reset {
            if rd > now {
                tr_fmt(lang, "5h limit resets in {0}", &[&format_reset_span(rd, lang)])
            } else {
                tr(lang, "5h limit has reset (waiting for next Codex run)").to_string()
            }
        } else {
            tr(lang, "5h limit").to_string()
        };

        let (r1_lbl, r1_pct, r1_val) = if let Some(sec) = rl.secondary_pct {
            let tail = match rl.secondary_reset {
                Some(wr) if wr > now => {
                    format!(" · {}", tr_fmt(lang, "resets in {0}", &[&format_reset_span(wr, lang)]))
                }
                _ => String::new(),
            };
            (tr(lang, "WEEK · CODEX").to_string(), sec, format!("{}%{}", sec, tail))
        } else {
            (
                tr(lang, "SESSIONS (24H)").to_string(),
                (sess_today as i32 * 10).min(100),
                tr_fmt(lang, "{0} sessions", &[&sess_today.to_string()]),
            )
        };

        let sessions_txt = if codex_procs > 0 {
            tr_fmt(lang, "{0} CLI running", &[&codex_procs.to_string()])
        } else if recent_write {
            tr(lang, "Recent CLI session").to_string()
        } else {
            tr(lang, "Idle").to_string()
        };

        ProviderSnapshot {
            id: "codex".to_string(),
            short: "CX".to_string(),
            title: "CODEX USAGE".to_string(),
            enabled: true,
            active: is_active,
            busy,
            waiting: 0,
            model_badge: badge.clone(),
            is_estimate,
            pct,
            pct_5h: rl.primary_pct,
            pct_week: rl.secondary_pct,
            pct2: rl.secondary_pct,
            reset_at: rl.primary_reset,
            display_num: if is_estimate { "--".to_string() } else { pct.to_string() },
            display_unit: if is_estimate { String::new() } else { "%".to_string() },
            main_color: "#FF34D399".to_string(),
            pill_color: "#FF34D399".to_string(),
            reset_line: reset_txt,
            row1_lbl: r1_lbl,
            row1_val: r1_val,
            row1_pct: r1_pct,
            row1_color: "#FF2DD4BF".to_string(),
            row2_lbl: tr_fmt(lang, "{0} · 24H TOKENS", &[&badge]),
            row2_val: format!("{} tok", format_compact_tokens(tok_today)),
            row2_pct: tok_pct,
            row2_color: "#FF38BDF8".to_string(),
            sessions_txt,
            sessions_list: Vec::new(),
            status_page: "https://status.openai.com".to_string(),
            status_txt: if is_estimate {
                tr(lang, "Waiting for Codex to log its limits").to_string()
            } else {
                tr(lang, "Plan limits from Codex CLI logs").to_string()
            },
            day_line1: tr_fmt(
                lang,
                "{0} sessions · {1} tokens (24h)",
                &[&sess_today.to_string(), &format_compact_tokens(tok_today)],
            ),
            day_line2: tr_fmt(
                lang,
                "Model: {0}",
                &[if latest_model.is_empty() { "gpt-codex" } else { &latest_model }],
            ),
            spark_colors: Vec::new(),
        }
    }
}
